//! Runs the plug-in separately from the console's command encoder.

use std::collections::HashSet;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use xiu_scheme::{Gpu, Host, SEED, Viewport};

use super::{Schemes, colour_pass, theme};

type Validation = Pin<Box<dyn Future<Output = Option<wgpu::Error>>>>;

pub(super) struct SchemeLayer {
    host: Host,
    selected: Option<&'static str>,
    failed: HashSet<&'static str>,
    notices: Vec<String>,
    context: Option<super::SchemeScope>,
    refresh: Option<f64>,
    live: bool,
    last_frame: Option<f64>,
    validations: Vec<Validation>,
}

impl SchemeLayer {
    pub(super) fn new(gpu: &Gpu<'_>, schemes: Schemes) -> Self {
        Self {
            host: Host::new(gpu, schemes.registry, SEED, theme()),
            selected: None,
            failed: HashSet::new(),
            notices: Vec::new(),
            context: schemes.scope,
            refresh: None,
            live: false,
            last_frame: None,
            validations: Vec::new(),
        }
    }

    pub(super) fn live(&mut self, refresh: Option<f64>) {
        self.live = true;
        self.refresh = refresh;
    }

    pub(super) fn select(&mut self, name: &str) -> bool {
        let Ok(next) = self.host.registry().saved(Some(name)) else {
            return false;
        };
        if self.selected != next {
            self.host.clear();
            self.last_frame = None;
            self.validations.clear();
            self.selected = next;
        }
        true
    }

    pub(super) fn active(&self) -> bool {
        self.selected
            .is_some_and(|name| !self.failed.contains(name))
    }

    pub(super) fn pause(&mut self) {
        self.host.pause();
        self.last_frame = None;
    }

    pub(super) fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    pub(super) fn encode(
        &mut self,
        gpu: &Gpu<'_>,
        target: &wgpu::TextureView,
        viewport: Viewport,
        time: Option<f64>,
        text_shown: bool,
    ) -> Option<wgpu::CommandBuffer> {
        let Some(time) = time else {
            self.pause();
            return None;
        };
        let name = self.selected.filter(|_| self.active())?;
        let scope = self.context;
        let refresh = self.refresh;
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut result = Ok(None);
            let mut draw = || {
                result = self.encode_selected(gpu, target, viewport, time, name);
            };
            if let Some(scope) = scope {
                scope(text_shown, refresh, &mut draw);
            } else {
                draw();
            }
            result
        }))
        .unwrap_or_else(|_| Err("the plug-in panicked".into()));
        match result {
            Ok(buffer) => buffer,
            Err(reason) => {
                self.host.clear();
                self.validations.clear();
                self.failed.insert(name);
                let notice = format!("Background scheme {name} disabled: {reason}");
                log::warn!("{notice}");
                self.notices.push(notice);
                None
            }
        }
    }

    fn encode_selected(
        &mut self,
        gpu: &Gpu<'_>,
        target: &wgpu::TextureView,
        viewport: Viewport,
        time: f64,
        name: &'static str,
    ) -> Result<Option<wgpu::CommandBuffer>, String> {
        if self.host.current() != Some(name) {
            let (_, checks) = checked(gpu.device, || self.host.select(gpu, name));
            self.validations.extend(checks);
            if self.live {
                self.host.pause();
            }
        }
        let mut failure = None;
        let mut cx = Context::from_waker(Waker::noop());
        self.validations
            .retain_mut(|check| match check.as_mut().poll(&mut cx) {
                Poll::Ready(error) => {
                    failure = failure.take().or(error);
                    false
                }
                Poll::Pending => true,
            });
        if let Some(error) = failure {
            return Err(error.to_string());
        }
        if !self.validations.is_empty() {
            return Ok(None);
        }

        // Some platforms stop delivering redraws without a visibility event.
        // Drop long gaps on live surfaces while preserving snapshot catch-up.
        if self.live && self.last_frame.is_some_and(|last| time - last > 1.0) {
            self.host.pause();
        }
        // wgpu-core resolves scopes immediately. Discard a rejected encoder before it
        // can invalidate the console or be submitted.
        let (buffer, checks) = checked(gpu.device, || -> Result<_, String> {
            self.host.try_frame(gpu, viewport, Some(time))?;
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            {
                let mut pass = colour_pass(
                    &mut encoder,
                    "background scheme",
                    target,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                );
                self.host.draw(&mut pass);
            }
            Ok(encoder.finish())
        });
        let buffer = buffer?;
        for check in checks {
            if let Some(error) = pollster::block_on(check) {
                return Err(error.to_string());
            }
        }
        self.last_frame = Some(time);
        Ok(Some(buffer))
    }
}

/// Does `work` of the plug-in and asks for each kind of error in it: one that nobody asks for costs the whole
/// renderer ([`super::super::errors`]), and this one shall cost the plug-in alone.
fn checked<T>(device: &wgpu::Device, work: impl FnOnce() -> T) -> (T, [Validation; 3]) {
    // Scopes end in the opposite order, also when `work` panics.
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let done = work();
    let checks: [Validation; 3] = [
        Box::pin(validation.pop()),
        Box::pin(internal.pop()),
        Box::pin(memory.pop()),
    ];
    (done, checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use xiu_scheme::{Entry, Registry, Scheme, Theme};

    #[derive(Debug, Default, PartialEq)]
    struct Calls {
        init: usize,
        steps: Vec<f64>,
        draws: usize,
    }

    thread_local! {
        static CALLS: RefCell<Calls> = RefCell::default();
    }

    struct Fake<const FAILURE: u8>;

    impl<const FAILURE: u8> Scheme for Fake<FAILURE> {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn description(&self) -> &'static str {
            "test layer"
        }

        fn init(&mut self, gpu: &Gpu<'_>, _: &Theme) {
            CALLS.with_borrow_mut(|calls| calls.init += 1);
            assert_ne!(FAILURE, 1, "init panic");
            if FAILURE == 2 {
                let module = gpu
                    .device
                    .create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: None,
                        source: wgpu::ShaderSource::Wgsl(
                            "@vertex fn vertex() -> @builtin(position) vec4f { return vec4f(0.0); }
                         @fragment fn fragment() -> @location(0) vec4f { return vec4f(1.0); }"
                                .into(),
                        ),
                    });
                let _ = gpu
                    .device
                    .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: None,
                        layout: None,
                        vertex: wgpu::VertexState {
                            module: &module,
                            entry_point: Some("no_such_entry_point"),
                            compilation_options: Default::default(),
                            buffers: &[],
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some("fragment"),
                            compilation_options: Default::default(),
                            targets: &[Some(wgpu::ColorTargetState {
                                format: gpu.format,
                                blend: None,
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        }),
                        primitive: Default::default(),
                        depth_stencil: None,
                        multisample: Default::default(),
                        multiview_mask: None,
                        cache: None,
                    });
            }
        }

        fn resize(&mut self, _: Viewport) {}

        fn update(&mut self, dt: f64) {
            CALLS.with_borrow_mut(|calls| calls.steps.push(dt));
            assert_ne!(FAILURE, 3, "step panic");
        }

        fn prepare(&mut self, gpu: &Gpu<'_>) {
            if FAILURE == 6 {
                crate::errors::tests::wrong_call(gpu.device);
            }
        }

        fn frame_status(&self) -> Result<(), &'static str> {
            let output = if FAILURE == 4 { f64::NAN } else { 0.0 };
            output.is_finite().then_some(()).ok_or("non-finite output")
        }

        fn draw(&self, _: &mut wgpu::RenderPass<'_>) {
            CALLS.with_borrow_mut(|calls| calls.draws += 1);
            assert_ne!(FAILURE, 5, "draw panic");
        }
    }

    fn schemes<const FAILURE: u8>() -> Schemes {
        Schemes {
            registry: Registry::new().with(|registry| {
                registry.add(Entry {
                    name: "fake",
                    description: "test layer",
                    make: |_| Box::new(Fake::<FAILURE>),
                });
            }),
            scope: None,
        }
    }

    fn target(gpu: &Gpu<'_>, size: (u32, u32)) -> wgpu::TextureView {
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gpu.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        target.create_view(&Default::default())
    }

    fn fixture<const FAILURE: u8>(gpu: &Gpu<'_>) -> (SchemeLayer, wgpu::TextureView) {
        let mut layer = SchemeLayer::new(gpu, schemes::<FAILURE>());
        layer.live(None);
        (layer, target(gpu, (32, 32)))
    }

    fn render(
        layer: &mut SchemeLayer,
        gpu: &Gpu<'_>,
        target: &wgpu::TextureView,
        at: Option<f64>,
    ) -> bool {
        let viewport = Viewport {
            size: (32, 32),
            scale: 1.0,
        };
        if let Some(buffer) = layer.encode(gpu, target, viewport, at, true) {
            gpu.queue.submit([buffer]);
            true
        } else {
            false
        }
    }

    #[test]
    fn scheme_pauses_without_gpu_work_and_resumes_at_zero_delta() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let gpu = Gpu {
            device: &device,
            queue: &queue,
            format: wgpu::TextureFormat::Rgba8Unorm,
        };
        let (mut layer, target) = fixture::<0>(&gpu);
        assert!(!render(&mut layer, &gpu, &target, Some(10.0)));
        assert!(layer.select("fake"));
        assert!(!render(&mut layer, &gpu, &target, None));
        assert_eq!(CALLS.take(), Calls::default());
        assert!(render(&mut layer, &gpu, &target, Some(10.0)));
        assert!(render(&mut layer, &gpu, &target, Some(10.0625)));
        layer.pause(); // No surface frame was drawn while the window was hidden.
        assert!(render(&mut layer, &gpu, &target, Some(700.0)));
        assert!(!render(&mut layer, &gpu, &target, None)); // A plain frame was drawn.
        assert!(render(&mut layer, &gpu, &target, Some(800.0)));
        assert!(render(&mut layer, &gpu, &target, Some(850.0)));
        assert!(layer.select("none"));
        assert!(!layer.active());
        assert!(!render(&mut layer, &gpu, &target, Some(900.0)));
        assert_eq!(
            CALLS.take(),
            Calls {
                init: 1,
                steps: vec![0.0, 0.0625, 0.0, 0.0, 0.0],
                draws: 5
            }
        );
    }

    fn stops_once<const FAILURE: u8>(reason: &str, expected: Calls) {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let gpu = Gpu {
            device: &device,
            queue: &queue,
            format: wgpu::TextureFormat::Rgba8Unorm,
        };
        let (mut layer, target) = fixture::<FAILURE>(&gpu);
        for t in [1.0, 2.0, 3.0] {
            assert!(layer.select("fake"));
            assert!(!render(&mut layer, &gpu, &target, Some(t)));
            assert!(!layer.active());
        }
        let notices = layer.take_notices();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("fake"), "{notices:?}");
        assert!(notices[0].contains(reason), "{notices:?}");
        assert!(layer.take_notices().is_empty());
        assert_eq!(CALLS.take(), expected);
    }

    #[test]
    fn scheme_init_panic_and_refused_pipeline_stop_at_init() {
        let init_only = || Calls {
            init: 1,
            ..Default::default()
        };
        stops_once::<1>("panicked", init_only());
        stops_once::<2>("no_such_entry_point", init_only());
    }

    #[test]
    fn scheme_step_panic_and_non_finite_output_stop_before_draw() {
        let stepped = || Calls {
            init: 1,
            steps: vec![0.0],
            draws: 0,
        };
        stops_once::<3>("panicked", stepped());
        stops_once::<4>("non-finite", stepped());
    }

    /// The renderer hears nothing of what the plug-in did wrong in its frame.
    #[test]
    fn scheme_error_costs_the_scheme_and_not_the_renderer() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let errors = crate::Errors::watch(&device);
        let gpu = Gpu {
            device: &device,
            queue: &queue,
            format: wgpu::TextureFormat::Rgba8Unorm,
        };
        let (mut layer, target) = fixture::<6>(&gpu);
        assert!(layer.select("fake"));
        for t in [1.0, 2.0] {
            assert!(!render(&mut layer, &gpu, &target, Some(t)));
            assert!(!layer.active());
        }
        assert_eq!(layer.take_notices().len(), 1);
        assert_eq!(errors.take(), None);
        // No device in tests runs out of memory or fails in itself: every kind has its scope, as the plug-in starts and
        // in its frame.
        let source: String = include_str!("scheme_layer.rs").split_whitespace().collect();
        let (source, _) = source.split_once("#[cfg(test)]modtests{").unwrap();
        for kind in ["OutOfMemory", "Internal", "Validation"] {
            let scope = format!("=device.push_error_scope(wgpu::ErrorFilter::{kind});");
            assert_eq!(source.matches(&scope).count(), 1, "{kind}");
        }
        assert_eq!(source.matches("=checked(gpu.device,||").count(), 2);
    }

    #[test]
    fn scheme_draw_panic_discards_its_commands() {
        stops_once::<5>(
            "panicked",
            Calls {
                init: 1,
                steps: vec![0.0],
                draws: 1,
            },
        );
    }

    #[test]
    fn scheme_draw_failure_still_submits_readable_terminal_on_plain_background() {
        use crate::glyphs::MissingBoxes;
        use crate::paint::Painter;
        use xiu_core::controls::Chrome;
        use xiu_core::shell::{LineKind, View, ViewRow};
        use xiu_glyphs::GlyphCache;

        let (device, queue) = wgpu::Device::noop(&Default::default());
        let device = std::sync::Arc::new(device);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let gpu = Gpu {
            device: &device,
            queue: &queue,
            format,
        };
        let size = (160, 96);
        let target = target(&gpu, size);
        let mut cache = GlyphCache::for_renderer(&device, &queue);
        let mut painter = Painter::new(
            &device,
            &queue,
            &cache,
            format,
            Box::new(MissingBoxes::new(1.0)),
            1.0,
        );
        painter.set_schemes(&device, &queue, schemes::<5>());
        painter.set_scheme("fake");
        let view = View {
            rows: vec![ViewRow {
                text: "readable".into(),
                kind: LineKind::Output,
            }],
            cursor: None,
            underlines: Vec::new(),
        };
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        cache.begin_frame();
        assert!(painter.paint(
            &device,
            &queue,
            &mut cache,
            &target,
            size,
            &view,
            Some(0.0),
            Chrome::at_start(true),
        ));
        assert!(pollster::block_on(validation.pop()).is_none());
        assert_eq!(painter.recorded.passes, ["console", "background", "panel"]);
        assert!(painter.text.instance_count() > 0);
        assert!(painter.scheme_dim.is_none());
        assert!(!painter.scheme_active());

        painter.set_schemes(&device, &queue, schemes::<0>());
        painter.set_scheme("fake");
        cache.begin_frame();
        painter.paint(
            &device,
            &queue,
            &mut cache,
            &target,
            size,
            &view,
            Some(0.0),
            Chrome::at_start(true),
        );
        assert!(
            painter.scheme_dim.is_some(),
            "the working scheme was dimmed under text"
        );
    }

    #[test]
    fn scheme_context_follows_the_host_that_draws_each_frame() {
        thread_local! {
            static CONTEXTS: RefCell<Vec<(bool, Option<f64>)>> = const { RefCell::new(Vec::new()) };
        }
        let context = |text, refresh, frame: &mut dyn FnMut()| {
            CONTEXTS.with_borrow_mut(|contexts| contexts.push((text, refresh)));
            frame();
        };
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let gpu = Gpu {
            device: &device,
            queue: &queue,
            format: wgpu::TextureFormat::Rgba8Unorm,
        };
        let make_layer = || {
            let mut schemes = schemes::<0>();
            schemes.scope = Some(context);
            let mut layer = SchemeLayer::new(&gpu, schemes);
            layer.select("fake");
            layer
        };
        let (mut window, mut page, mut snapshot) = (make_layer(), make_layer(), make_layer());
        window.live(Some(1.0 / 120.0));
        page.live(None);
        let target = target(&gpu, (32, 32));
        let viewport = Viewport {
            size: (32, 32),
            scale: 1.0,
        };
        for (layer, text) in [
            (&mut window, true),
            (&mut page, false),
            (&mut snapshot, true),
        ] {
            assert!(
                layer
                    .encode(&gpu, &target, viewport, Some(2.0), text)
                    .is_some()
            );
        }
        assert!(
            window
                .encode(&gpu, &target, viewport, Some(2.0), true)
                .is_some()
        );
        assert_eq!(
            CONTEXTS.take(),
            [
                (true, Some(1.0 / 120.0)),
                (false, None),
                (true, None),
                (true, Some(1.0 / 120.0))
            ]
        );
        assert_eq!(CALLS.take().steps, [0.0, 0.0, 2.0, 0.0]);
    }

    #[test]
    fn scheme_selected_on_a_replacement_device_starts_again() {
        for lost in [true, false] {
            let (device, queue) = wgpu::Device::noop(&Default::default());
            let gpu = Gpu {
                device: &device,
                queue: &queue,
                format: wgpu::TextureFormat::Rgba8Unorm,
            };
            let (mut layer, target) = fixture::<0>(&gpu);
            assert!(layer.select("fake"));
            assert!(render(&mut layer, &gpu, &target, Some(900.0)));
            if lost {
                device.destroy();
            }
        }
        assert_eq!(
            CALLS.take(),
            Calls {
                init: 2,
                steps: vec![0.0, 0.0],
                draws: 2
            }
        );
    }
}
