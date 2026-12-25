//! COM by hand, since windows-sys has no interfaces: tables of functions, counted objects, and
//! the strings and arrays that Windows frees. Every unsafe line of the provider is here. What an
//! element or a range answers is safe code in the parent module.
use super::super::uia_map::{Signal, Value};
use super::{Element, Pattern, Server, Span, System};
use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Weak};
use windows_sys::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, HWND, LPARAM, LRESULT, POINT,
    S_OK, SysAllocStringLen, SysFreeString, VARIANT_FALSE, VARIANT_TRUE, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::Com::SAFEARRAY;
use windows_sys::Win32::System::Ole::{
    SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement,
};
use windows_sys::Win32::System::Variant::{
    VARENUM, VARIANT, VT_BOOL, VT_BSTR, VT_I4, VT_R8, VT_UNKNOWN, VariantClear,
};
use windows_sys::Win32::UI::Accessibility::{
    NotificationKind_ActionCompleted, NotificationProcessing_All,
    NotificationProcessing_MostRecent, UiaClientsAreListening, UiaGetReservedNotSupportedValue,
    UiaHostProviderFromHwnd, UiaPoint, UiaRaiseAutomationEvent,
    UiaRaiseAutomationPropertyChangedEvent, UiaRaiseNotificationEvent,
    UiaRaiseStructureChangedEvent, UiaRect, UiaReturnRawElementProvider, UiaRootObjectId,
    WindowVisualState_Maximized, WindowVisualState_Minimized, WindowVisualState_Normal,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsZoomed, WM_GETOBJECT};
use windows_sys::core::{BOOL, BSTR, GUID, HRESULT, IID_IUnknown, IUnknown_Vtbl};

pub(super) type Answer<T> = Result<T, HRESULT>;

/// What an interface pointer points to: the table of the interface, and the object it is of.
#[repr(C)]
pub(super) struct Face {
    table: *const c_void,
    object: *const c_void,
}

/// The names of an interface with its table.
type Interface = (&'static [GUID], *const c_void);

/// What can be handed out as a COM object. It is asked from any thread.
pub(super) trait Class: Send + Sync + 'static {
    /// Known to nobody else: whoever answers to it is one of ours.
    const OWN: GUID;
    const FACES: &'static [Interface];

    /// Whether this object has the interface. Always the same answer for one object.
    fn has(&self, _face: usize) -> bool {
        true
    }
}

struct Object<T> {
    /// One for each of [`Class::FACES`], never moved or changed.
    faces: Box<[Face]>,
    inner: T,
}

impl<T: Class> Object<T> {
    fn new(inner: T) -> Arc<Self> {
        Arc::new_cyclic(|me: &Weak<Self>| Self {
            faces: T::FACES
                .iter()
                .map(|(_, table)| Face {
                    table: *table,
                    object: me.as_ptr().cast(),
                })
                .collect(),
            inner,
        })
    }

    fn face(&self, face: usize) -> *mut c_void {
        std::ptr::from_ref(&self.faces[face]).cast_mut().cast()
    }

    /// An interface pointer with a reference of its own, which the receiver releases.
    fn hand_out(inner: T, face: usize) -> *mut c_void {
        let object = Self::new(inner);
        let pointer = object.face(face);
        let _counted = Arc::into_raw(object);
        pointer
    }
}

fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

/// The object behind an interface pointer.
///
/// # Safety
/// `this` is a face of a living `Object<T>`, and it lives for `'a`.
unsafe fn object<'a, T: Class>(this: *mut c_void) -> &'a Object<T> {
    // SAFETY: the caller's promise. A face keeps the address of its object, which never moves.
    unsafe { &*(*this.cast::<Face>()).object.cast::<Object<T>>() }
}

unsafe extern "system" fn query<T: Class>(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM calls with a face of a living object, `out` can be written, and `iid` is null
    // or an id. The new reference is counted before it is given away.
    unsafe {
        *out = std::ptr::null_mut();
        let Some(iid) = iid.as_ref() else {
            return E_INVALIDARG;
        };
        let object = object::<T>(this);
        let face = if same(iid, &IID_IUnknown) || same(iid, &T::OWN) {
            Some(0)
        } else {
            let named = |(ids, _): &Interface| ids.iter().any(|id| same(id, iid));
            T::FACES.iter().position(named)
        };
        let Some(face) = face.filter(|f| object.inner.has(*f)) else {
            return E_NOINTERFACE;
        };
        Arc::increment_strong_count(std::ptr::from_ref(object));
        *out = object.face(face);
    }
    S_OK
}

unsafe extern "system" fn add_ref<T: Class>(this: *mut c_void) -> u32 {
    // SAFETY: COM calls with a face of a living object. The borrowed count is not given back.
    unsafe {
        let object = std::ptr::from_ref(object::<T>(this));
        Arc::increment_strong_count(object);
        let object = std::mem::ManuallyDrop::new(Arc::from_raw(object));
        Arc::strong_count(&object) as u32
    }
}

unsafe extern "system" fn release<T: Class>(this: *mut c_void) -> u32 {
    // SAFETY: the caller gives back a reference that it holds, so the object lives until here.
    let object = unsafe { Arc::from_raw(std::ptr::from_ref(object::<T>(this))) };
    Arc::strong_count(&object) as u32 - 1
}

const fn unknown<T: Class>() -> IUnknown_Vtbl {
    IUnknown_Vtbl {
        QueryInterface: query::<T>,
        AddRef: add_ref::<T>,
        Release: release::<T>,
    }
}

/// Drops a reference to any COM object.
///
/// # Safety
/// `pointer` is an interface pointer whose reference the caller gives away.
unsafe fn let_go(pointer: *mut c_void) {
    // SAFETY: every interface pointer points to a table that starts with IUnknown's.
    unsafe { ((**pointer.cast::<*const IUnknown_Vtbl>()).Release)(pointer) };
}

/// A panic must not cross into Windows, where it would end the program with all its tabs.
fn guard<T>(work: impl FnOnce() -> Answer<T>) -> Answer<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err(E_FAIL))
}

/// An answer in the form that Windows takes. The receiver frees it.
pub(super) trait Give {
    type Raw: Copy;
    /// For an answer that failed.
    fn none() -> Self::Raw;
    fn give(self) -> Answer<Self::Raw>;
}

macro_rules! plain {
    ($($from:ty => $raw:ty, $none:expr, $give:expr;)*) => {$(
        impl Give for $from {
            type Raw = $raw;
            fn none() -> $raw {
                $none
            }
            fn give(self) -> Answer<$raw> {
                let give: fn($from) -> Answer<$raw> = $give;
                give(self)
            }
        }
    )*};
}

/// One interface of an element.
pub(super) struct Facet(pub Element, pub usize);

/// A pointer from Windows that already has its reference, or null.
pub(super) struct Foreign(*mut c_void);

impl Foreign {
    pub const NONE: Self = Self(std::ptr::null_mut());
}

plain! {
    bool => BOOL, 0, |b| Ok(b.into());
    i32 => i32, 0, Ok;
    f64 => f64, 0., Ok;
    super::Area => UiaRect, UiaRect::default(), |((left, top), (right, bottom))| Ok(UiaRect {
        left,
        top,
        width: right - left,
        height: bottom - top,
    });
    String => BSTR, std::ptr::null(), |s| bstr(&s);
    Foreign => *mut c_void, std::ptr::null_mut(), |f| Ok(f.0);
    Option<Facet> => *mut c_void, std::ptr::null_mut(), |f| Ok(f.map_or(std::ptr::null_mut(), |f| {
        Object::hand_out(f.0, f.1)
    }));
    Option<Span> => *mut c_void, std::ptr::null_mut(), |s| Ok(s.map_or(std::ptr::null_mut(), |s| {
        Object::hand_out(s, 0)
    }));
    Option<Vec<i32>> => *mut SAFEARRAY, std::ptr::null_mut(), |v| match v {
        Some(v) => array(VT_I4, v.len(), |i| std::ptr::from_ref(&v[i]).cast()),
        None => Ok(std::ptr::null_mut()),
    };
    Vec<f64> => *mut SAFEARRAY, std::ptr::null_mut(), |v| {
        array(VT_R8, v.len(), |i| std::ptr::from_ref(&v[i]).cast())
    };
    Vec<Facet> => *mut SAFEARRAY, std::ptr::null_mut(), |v| {
        objects(v.into_iter().map(|f| Object::hand_out(f.0, f.1)).collect())
    };
    Vec<Span> => *mut SAFEARRAY, std::ptr::null_mut(), |v| {
        objects(v.into_iter().map(|s| Object::hand_out(s, 0)).collect())
    };
    Option<Value> => VARIANT, VARIANT::default(), variant;
}

fn bstr(text: &str) -> Answer<BSTR> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let length = u32::try_from(wide.len()).map_err(|_| E_OUTOFMEMORY)?;
    // SAFETY: Windows copies `length` units from the buffer.
    let text = unsafe { SysAllocStringLen(wide.as_ptr(), length) };
    if text.is_null() {
        return Err(E_OUTOFMEMORY);
    }
    Ok(text)
}

/// An array of `len` elements, each read from where `at` points: to the value, or for objects
/// to the object itself.
fn array(kind: VARENUM, len: usize, at: impl Fn(usize) -> *const c_void) -> Answer<*mut SAFEARRAY> {
    // SAFETY: a new vector of `len` elements. Each is copied from a pointer to a value of `kind`,
    // and of an object Windows takes a reference of its own.
    unsafe {
        let array = SafeArrayCreateVector(kind, 0, len as u32);
        if array.is_null() {
            return Err(E_OUTOFMEMORY);
        }
        for i in 0..len {
            let code = SafeArrayPutElement(array, &(i as i32), at(i));
            if code != S_OK {
                SafeArrayDestroy(array);
                return Err(code);
            }
        }
        Ok(array)
    }
}

fn objects(all: Vec<*mut c_void>) -> Answer<*mut SAFEARRAY> {
    let array = array(VT_UNKNOWN, all.len(), |i| all[i]);
    for pointer in all {
        // SAFETY: handed out for this array, which has its own references by now.
        unsafe { let_go(pointer) };
    }
    array
}

fn variant(value: Option<Value>) -> Answer<VARIANT> {
    let mut out = VARIANT::default();
    let Some(value) = value else { return Ok(out) };
    // SAFETY: the zeroed variant is empty. Each arm writes the field that its kind names, and the
    // variant then owns the string or the reference in it.
    unsafe {
        let v = &mut out.Anonymous.Anonymous;
        match value {
            Value::Bool(on) => {
                v.vt = VT_BOOL;
                v.Anonymous.boolVal = if on { VARIANT_TRUE } else { VARIANT_FALSE };
            }
            Value::Int(n) => {
                v.vt = VT_I4;
                v.Anonymous.lVal = n;
            }
            Value::Text(text) => {
                v.Anonymous.bstrVal = bstr(&text)?;
                v.vt = VT_BSTR;
            }
            Value::NotSupported => {
                let mut pointer = std::ptr::null_mut();
                let code = UiaGetReservedNotSupportedValue(&mut pointer);
                if code != S_OK {
                    return Err(code);
                }
                v.Anonymous.punkVal = pointer;
                v.vt = VT_UNKNOWN;
            }
        }
    }
    Ok(out)
}

/// An argument as Windows passes it, made safe to use.
pub(super) trait Take {
    type Taken;
    /// # Safety
    /// The argument is what the interface says of it, and lives until the method returns.
    unsafe fn take(self) -> Self::Taken;
}

macro_rules! as_it_is {
    ($($kind:ty),*) => {$(
        impl Take for $kind {
            type Taken = Self;
            unsafe fn take(self) -> Self {
                self
            }
        }
    )*};
}
as_it_is!(i32, f64);

impl Take for UiaPoint {
    type Taken = (f64, f64);
    unsafe fn take(self) -> (f64, f64) {
        (self.x, self.y)
    }
}

/// No attribute is searched for, so its value is not looked at.
impl Take for VARIANT {
    type Taken = ();
    unsafe fn take(self) {}
}

/// A string that ends with a zero, as a BSTR does too.
impl Take for *const u16 {
    type Taken = Option<String>;
    unsafe fn take(self) -> Option<String> {
        if self.is_null() {
            return None;
        }
        // SAFETY: not null, so it is a string with a zero at its end.
        let units = unsafe {
            let length = (0..).take_while(|i| *self.add(*i) != 0).count();
            std::slice::from_raw_parts(self, length)
        };
        Some(String::from_utf16_lossy(units))
    }
}

/// An element or a range that the caller holds. None when it is null or not one of ours.
#[repr(transparent)]
pub(super) struct Theirs<T>(*mut c_void, PhantomData<T>);

impl<T: Class + Clone> Take for Theirs<T> {
    type Taken = Option<T>;
    unsafe fn take(self) -> Option<T> {
        if self.0.is_null() {
            return None;
        }
        // SAFETY: not null, so it is an interface pointer that lives for the call. Only our own
        // objects of this class answer to its private name, and the answer is let go again.
        unsafe {
            let mut own = std::ptr::null_mut();
            let table = *self.0.cast::<*const IUnknown_Vtbl>();
            if ((*table).QueryInterface)(self.0, &T::OWN, &mut own) != S_OK {
                return None;
            }
            let inner = object::<T>(own).inner.clone();
            let_go(own);
            Some(inner)
        }
    }
}

/// A second answer.
#[repr(transparent)]
pub(super) struct Flag(*mut BOOL);

impl Flag {
    pub fn set(&self, on: bool) -> Answer<()> {
        if self.0.is_null() {
            return Err(E_POINTER);
        }
        // SAFETY: only `take` hands a flag to safe code, with a place that can be written.
        unsafe { *self.0 = on.into() };
        Ok(())
    }
}

impl Take for Flag {
    type Taken = Self;
    unsafe fn take(self) -> Self {
        self
    }
}

fn code(answer: Answer<()>) -> HRESULT {
    answer.err().unwrap_or(S_OK)
}

/// Writes an answer, or the empty one when it failed.
///
/// # Safety
/// `out` can be written.
unsafe fn finish<T: Give>(answer: Answer<T>, out: *mut T::Raw) -> HRESULT {
    let (raw, code) = match answer.and_then(T::give) {
        Ok(raw) => (raw, S_OK),
        Err(code) => (T::none(), code),
    };
    // SAFETY: the caller's promise.
    unsafe { out.write(raw) };
    code
}

/// An interface: its table, and what each method of it does. A method without an answer has no
/// place to write one.
macro_rules! interface {
    (@finish $answer:ident) => { code($answer) };
    (@finish $answer:ident $out:ident $kind:ty) => { finish::<$kind>($answer, $out) };
    (@kind) => { () };
    (@kind $kind:ty) => { $kind };
    ($table:ident, $id:literal of $class:ty {
        $($method:ident($($arg:ident: $raw:ty),*) $(-> $kind:ty)? = $run:expr;)*
    }) => {
        #[repr(C)]
        pub(super) struct $table {
            unknown: IUnknown_Vtbl,
            $(pub $method: unsafe extern "system" fn(
                *mut c_void $(, $raw)* $(, *mut <$kind as Give>::Raw)?
            ) -> HRESULT,)*
        }

        impl $table {
            pub const ID: GUID = GUID::from_u128($id);
            const HERE: &'static Self = {
                $(unsafe extern "system" fn $method(
                    this: *mut c_void $(, $arg: $raw)* $(, out: *mut <$kind as Give>::Raw)?
                ) -> HRESULT {
                    type Run = fn(
                        &$class $(, <$raw as Take>::Taken)*
                    ) -> Answer<interface!(@kind $($kind)?)>;
                    let run: Run = $run;
                    // Nothing is done for a caller that cannot hear of it.
                    $(if <*mut <$kind as Give>::Raw>::is_null(out) {
                        return E_POINTER;
                    })?
                    // SAFETY: Windows calls with a face of a living object of this class, with
                    // arguments of these types, and `out` is a place for the answer.
                    unsafe {
                        let object = object::<$class>(this);
                        $(let $arg = Take::take($arg);)*
                        let answer = guard(|| run(&object.inner $(, $arg)*));
                        interface!(@finish answer $(out $kind)?)
                    }
                })*
                &Self { unknown: unknown::<$class>(), $($method,)* }
            };
        }
    };
}

interface!(SimpleTable, 0xd6dd68d1_86fd_4332_8666_9abedea2d24c of Element {
    options() -> i32 = |_| Ok(super::OPTIONS);
    pattern(id: i32) -> Option<Facet> = |e, id| {
        Ok(e.pattern(id)?.map(|p| Facet(e.clone(), face_of(p))))
    };
    property(id: i32) -> Option<Value> = Element::property;
    host() -> Foreign = Element::host;
});

interface!(FragmentTable, 0xf7063da8_8359_439c_9297_bbc5299a7d87 of Element {
    navigate(direction: i32) -> Option<Facet> = |e, d| fragment(e.navigate(d));
    runtime_id() -> Option<Vec<i32>> = Element::runtime_id;
    bounds() -> super::Area = Element::bounds;
    embedded() -> Option<Vec<i32>> = |_| Ok(None);
    set_focus() = Element::set_focus;
    root() -> Option<Facet> = |e| Ok(Some(Facet(e.root()?, ROOT)));
});

interface!(RootTable, 0x620ce2a5_ab8f_40a9_86cb_de3c75599b58 of Element {
    at_point(x: f64, y: f64) -> Option<Facet> = |e, x, y| fragment(e.at_point((x, y)));
    focused() -> Option<Facet> = |e| fragment(e.focused());
});

interface!(InvokeTable, 0x54fcb24b_e18e_47a2_b4d3_eccbe77599a2 of Element {
    invoke() = Element::press;
});

interface!(ToggleTable, 0x56d00bd0_c4f4_433c_a836_1a52a57e0892 of Element {
    toggle() = Element::press;
    state() -> i32 = Element::toggle_state;
});

interface!(ValueTable, 0xc7935180_6fb3_4201_b174_7df73adbf64a of Element {
    set(text: *const u16) = |e, text| e.set_value(text.ok_or(E_INVALIDARG)?);
    value() -> String = Element::value;
    read_only() -> bool = Element::read_only;
});

interface!(SelectionTable, 0xfb8b03af_3bdf_48d4_bd36_1a65793be168 of Element {
    selected() -> Vec<Facet> = |e| {
        Ok(e.selected()?.into_iter().map(|e| Facet(e, SIMPLE)).collect())
    };
    several() -> bool = |_| Ok(false);
    required() -> bool = |_| Ok(true);
});

interface!(ItemTable, 0x2acad808_b2d4_452d_a407_91ff1ad167b2 of Element {
    select() = Element::select;
    add() = Element::add_to_selection;
    remove() = |_| Err(super::INVALID_OPERATION);
    selected() -> bool = Element::is_selected;
    container() -> Option<Facet> = |e| Ok(e.container()?.map(|e| Facet(e, SIMPLE)));
});

interface!(ScrollTable, 0xb38b8077_1fc3_42a5_8cae_d40c2215055a of Element {
    scroll(across: i32, down: i32) = Element::scroll;
    set_percent(across: f64, down: f64) = Element::scroll_to;
    across() -> f64 = |_| Ok(super::NO_SCROLL);
    down() -> f64 = |e| Ok(e.scrolled()?.0);
    width() -> f64 = |_| Ok(100.);
    height() -> f64 = |e| Ok(e.scrolled()?.1);
    can_across() -> bool = |_| Ok(false);
    can_down() -> bool = Element::scrolls;
});

interface!(WindowTable, 0x987df77b_db06_4d77_8f8a_86a9c3bb90b9 of Element {
    set_state(state: i32) = Element::set_window_state;
    close() = Element::close_window;
    wait(_time: i32) -> bool = |_, _| Ok(true);
    can_maximise() -> bool = Element::can_maximise;
    can_minimise() -> bool = Element::can_minimise;
    modal() -> bool = Element::is_modal;
    state() -> i32 = Element::window_state;
    interaction() -> i32 = |_| Ok(super::READY);
    topmost() -> bool = |_| Ok(false);
});

interface!(TextTable, 0x3589c92c_63f3_4367_99bb_ada653b77cf2 of Element {
    selection() -> Vec<Span> = Element::text_selection;
    visible() -> Vec<Span> = Element::visible_text;
    from_child(child: Theirs<Element>) -> Option<Span> = |e, child| {
        e.text_of_child(&child.ok_or(E_INVALIDARG)?).map(Some)
    };
    from_point(point: UiaPoint) -> Option<Span> = |e, point| e.text_at(point).map(Some);
    document() -> Option<Span> = |e| e.whole_text().map(Some);
    selects() -> i32 = Element::text_selects;
    from_annotation(_note: Theirs<Element>) -> Option<Span> = |_, _| Err(E_INVALIDARG);
    caret(active: Flag) -> Option<Span> = |e, active| {
        let (focused, caret) = e.caret()?;
        active.set(focused)?;
        Ok(caret)
    };
});

interface!(RangeTable, 0x5347ad7b_c355_46f8_aff5_909033582f63 of Span {
    duplicate() -> Option<Span> = |s| Ok(Some(s.clone()));
    compare(other: Theirs<Span>) -> bool = |s, other| {
        Ok(s.same(&other.ok_or(E_INVALIDARG)?))
    };
    compare_ends(end: i32, other: Theirs<Span>, of: i32) -> i32 = |s, end, other, of| {
        s.compare_ends(end, &other.ok_or(E_INVALIDARG)?, of)
    };
    expand(unit: i32) = Span::expand;
    find_attribute(_id: i32, _value: VARIANT, _backward: BOOL) -> Option<Span> = |_, _, (), _| {
        Ok(None)
    };
    find(text: *const u16, backward: BOOL, any_case: BOOL) -> Option<Span> = |s, text, back, any| {
        s.find(&text.unwrap_or_default(), back != 0, any != 0)
    };
    attribute(id: i32) -> Option<Value> = Span::attribute;
    bounds() -> Vec<f64> = Span::bounds;
    element() -> Option<Facet> = |s| Ok(Some(Facet(s.element()?, SIMPLE)));
    text(most: i32) -> String = Span::text;
    shift(unit: i32, count: i32) -> i32 = Span::shift;
    shift_end(end: i32, unit: i32, count: i32) -> i32 = Span::shift_end;
    set_end(end: i32, other: Theirs<Span>, of: i32) = |s, end, other, of| {
        s.set_end(end, &other.ok_or(E_INVALIDARG)?, of)
    };
    select() = |s| s.request(super::RangeOp::Select);
    add() = |s| s.request(super::RangeOp::Add);
    remove() = |s| s.request(super::RangeOp::Remove);
    into_view(top: BOOL) = |s, top| s.request(super::RangeOp::Reveal{top:top!=0});
    children() -> Vec<Facet> = |s| {
        Ok(s.children()?.into_iter().map(|e| Facet(e, SIMPLE)).collect())
    };
});

/// ITextProvider2.
pub(super) const TEXT_2: GUID = GUID::from_u128(0x0dc5e6ed_3e16_4bf1_8f9a_a979878bc195);

const SIMPLE: usize = 0;
const FRAGMENT: usize = 1;
const ROOT: usize = 2;

fn fragment(element: Answer<Option<Element>>) -> Answer<Option<Facet>> {
    Ok(element?.map(|e| Facet(e, FRAGMENT)))
}

fn face_of(pattern: Pattern) -> usize {
    match pattern {
        Pattern::Invoke => 3,
        Pattern::Toggle => 4,
        Pattern::Value => 5,
        Pattern::Selection => 6,
        Pattern::SelectionItem => 7,
        Pattern::Scroll => 8,
        Pattern::Window => 9,
        Pattern::Text | Pattern::Text2 => 10,
    }
}

const fn table<T>(table: &'static T) -> *const c_void {
    std::ptr::from_ref(table).cast()
}

impl Class for Element {
    const OWN: GUID = GUID::from_u128(0x3b0d6f5e_7f0a_4f0e_9a56_5b8f6f1c2d71);
    const FACES: &'static [Interface] = &[
        (&[SimpleTable::ID], table(SimpleTable::HERE)),
        (&[FragmentTable::ID], table(FragmentTable::HERE)),
        (&[RootTable::ID], table(RootTable::HERE)),
        (&[InvokeTable::ID], table(InvokeTable::HERE)),
        (&[ToggleTable::ID], table(ToggleTable::HERE)),
        (&[ValueTable::ID], table(ValueTable::HERE)),
        (&[SelectionTable::ID], table(SelectionTable::HERE)),
        (&[ItemTable::ID], table(ItemTable::HERE)),
        (&[ScrollTable::ID], table(ScrollTable::HERE)),
        (&[WindowTable::ID], table(WindowTable::HERE)),
        // The second version has the first one's methods in the same places.
        (&[TextTable::ID, TEXT_2], table(TextTable::HERE)),
    ];

    /// Only the window is a root. Windows takes an element that says so for one.
    fn has(&self, face: usize) -> bool {
        face != ROOT || self.is_root()
    }
}

impl Class for Span {
    const OWN: GUID = GUID::from_u128(0x9c1f2a44_52d3_4c19_8d0e_0a6e4b7d9e12);
    const FACES: &'static [Interface] = &[(&[RangeTable::ID], table(RangeTable::HERE))];
}

/// The window as Windows knows it.
struct Native(isize);

impl Native {
    fn window(&self) -> HWND {
        self.0 as HWND
    }
}

/// Frees what a variant holds. Windows copies what it keeps of an event.
struct Passed(VARIANT);

impl Drop for Passed {
    fn drop(&mut self) {
        // SAFETY: made by `variant`, and cleared once.
        unsafe { VariantClear(&mut self.0) };
    }
}

impl System for Native {
    fn origin(&self) -> Option<(f64, f64)> {
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: a window handle, which may have gone, and a point to write.
        let there = unsafe { ClientToScreen(self.window(), &mut at) } != 0;
        there.then_some((f64::from(at.x), f64::from(at.y)))
    }

    fn state(&self) -> i32 {
        // SAFETY: questions about a window handle, which may have gone.
        let (small, large) = unsafe { (IsIconic(self.window()), IsZoomed(self.window())) };
        match (small != 0, large != 0) {
            (true, _) => WindowVisualState_Minimized,
            (_, true) => WindowVisualState_Maximized,
            _ => WindowVisualState_Normal,
        }
    }

    fn host(&self) -> Answer<Foreign> {
        let mut host = std::ptr::null_mut();
        // SAFETY: a window handle, which may have gone, and a place for the pointer.
        match unsafe { UiaHostProviderFromHwnd(self.window(), &mut host) } {
            S_OK => Ok(Foreign(host)),
            code => Err(code),
        }
    }

    fn listening(&self) -> bool {
        // SAFETY: takes nothing.
        unsafe { UiaClientsAreListening() != 0 }
    }

    fn raise(&self, element: Element, signal: Signal) {
        let object = Object::new(element);
        let provider = object.face(SIMPLE);
        // SAFETY: the provider lives until this function ends, and Windows counts references of
        // its own. Strings and variants are only lent, and freed here after the call.
        let code = unsafe {
            match signal {
                Signal::Event(_, id) => UiaRaiseAutomationEvent(provider, id),
                Signal::Structure(_, kind) => {
                    UiaRaiseStructureChangedEvent(provider, kind, std::ptr::null_mut(), 0)
                }
                Signal::Property {
                    property, old, new, ..
                } => {
                    let (Ok(old), Ok(new)) = (variant(old).map(Passed), variant(new).map(Passed))
                    else {
                        return;
                    };
                    UiaRaiseAutomationPropertyChangedEvent(provider, property, old.0, new.0)
                }
                Signal::Say { text, latest, .. } => {
                    let (how, name) = if latest {
                        (NotificationProcessing_MostRecent, "XiuNotice")
                    } else {
                        (NotificationProcessing_All, "XiuOutput")
                    };
                    let (text, name) = (bstr(&text), bstr(name));
                    let code = match (text, name) {
                        (Ok(text), Ok(name)) => UiaRaiseNotificationEvent(
                            provider,
                            NotificationKind_ActionCompleted,
                            how,
                            text,
                            name,
                        ),
                        _ => E_OUTOFMEMORY,
                    };
                    for text in [text, name].into_iter().flatten() {
                        SysFreeString(text);
                    }
                    code
                }
            }
        };
        if code < 0 {
            log::debug!("UI Automation took no event: {code:#x}");
        }
    }
}

thread_local! {
    /// The window of this thread, as for [`crate::os::EndSubclass`]. The callback never borrows
    /// the window's model, so a message may come while that is at work.
    static SERVER: std::cell::RefCell<Option<Arc<Server>>> = const { std::cell::RefCell::new(None) };
}

/// Whether a message asks for the root of the tree. The number comes in 32 bits, with or without
/// its sign.
fn asks_for_root(message: u32, lparam: LPARAM) -> bool {
    message == WM_GETOBJECT && lparam as i32 == UiaRootObjectId
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if asks_for_root(message, lparam)
        && let Some(server) = SERVER.with(|s| s.borrow().clone())
    {
        let root = Object::new(server.answer());
        // SAFETY: the message's own numbers, and a provider that lives for the call.
        return unsafe { UiaReturnRawElementProvider(window, wparam, lparam, root.face(SIMPLE)) };
    }
    // SAFETY: the message goes on down the window's chain.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// The window answers UI Automation while this lives.
pub(super) struct Hook {
    server: Arc<Server>,
    window: Arc<winit::window::Window>,
}

/// None when the window's messages cannot be had.
pub(super) fn hook(
    window: &Arc<winit::window::Window>,
    server: impl FnOnce(Box<dyn System>) -> Arc<Server>,
) -> Option<Hook> {
    let handle = crate::os::hwnd(window)?;
    // SAFETY: put in and taken out on the window's thread, and it holds no Rust pointer.
    if unsafe { SetWindowSubclass(handle, Some(procedure), 1, 0) } == 0 {
        return None;
    }
    let server = server(Box::new(Native(handle as isize)));
    SERVER.with(|s| s.replace(Some(server.clone())));
    Some(Hook {
        server,
        window: window.clone(),
    })
}

impl Hook {
    pub fn server(&self) -> &Arc<Server> {
        &self.server
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        SERVER.with(|s| s.replace(None));
        let Some(window) = crate::os::hwnd(&self.window) else {
            return;
        };
        // SAFETY: this hook still owns the window. The second call, as Windows asks for it, lets
        // go of what was handed out for the window.
        unsafe {
            RemoveWindowSubclass(window, Some(procedure), 1);
            if self.server.was_asked() {
                UiaReturnRawElementProvider(window, 0, 0, std::ptr::null_mut());
            }
        }
    }
}

#[cfg(test)]
pub(super) mod client;
