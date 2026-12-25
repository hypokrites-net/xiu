//! One window's transient console pose. All pointer coordinates are physical pixels.

mod camera;
pub use camera::{Camera, Grid, Matrix};

pub type Point = (f64, f64);

/// Eye distances in focal lengths. Even at maximum tilt the nearest corner is
/// at least 0.8 - sqrt(2)/2 from the eye, in front of the near clip plane.
pub const NEAREST: f64 = 0.8;
pub const FARTHEST: f64 = 8.0;
const MAX_TURN: f64 = 70.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    yaw: f64,
    pitch: f64,
    distance: f64,
}

impl Pose {
    pub const FLAT: Self = Self {
        yaw: 0.0,
        pitch: 0.0,
        distance: 1.0,
    };

    pub fn distance(self) -> f64 {
        self.distance
    }
}

/// Exact modifier chords. Alt, Super and all other combinations are Other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chord {
    Ctrl,
    CtrlShift,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    LeftDown(Point),
    Move(Point),
    LeftUp,
    /// Signed lines. Negative wheel Y pushes the panel away.
    Wheel(f64),
    Digit0,
    /// Lost focus, capture, modifier or input owner.
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene {
    pose: Pose,
    drag: Option<Point>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            pose: Pose::FLAT,
            drag: None,
        }
    }
}

impl Scene {
    pub fn pose(&self) -> Pose {
        self.pose
    }

    /// True consumes this event, including a wheel at a stop. The caller can
    /// compare poses across the call to coalesce redraws.
    pub fn input(&mut self, event: Input, chord: Chord, program_mouse: bool) -> bool {
        if event == Input::Digit0 && chord == Chord::CtrlShift {
            *self = Self::default();
            return true;
        }
        if program_mouse || chord != Chord::Ctrl || event == Input::Cancel {
            self.drag = None;
            return false;
        }
        match event {
            Input::LeftDown(p) if finite(p) => self.drag = Some(p),
            Input::Move(p) if finite(p) => {
                let Some((x, y)) = self.drag else {
                    return false;
                };
                let turn =
                    |angle: f64, delta: f64| (angle + delta / 4.0).clamp(-MAX_TURN, MAX_TURN);
                self.pose.yaw = turn(self.pose.yaw, p.0 - x);
                self.pose.pitch = turn(self.pose.pitch, p.1 - y);
                self.drag = Some(p);
            }
            Input::LeftUp => return self.drag.take().is_some(),
            Input::Wheel(lines) if lines.is_finite() && lines != 0.0 => {
                self.pose.distance = (self.pose.distance - lines / 8.0).clamp(NEAREST, FARTHEST);
            }
            Input::Move(_) | Input::LeftDown(_) => {
                self.drag = None;
                return false;
            }
            _ => return false,
        }
        true
    }
}

fn finite((x, y): Point) -> bool {
    x.is_finite() && y.is_finite()
}

/// The registry removes the command name. On success replace the entire
/// window scene, cancelling any captured drag just as Ctrl+Shift+0 does.
pub fn command(args: &[String]) -> Result<Scene, &'static str> {
    match args {
        [verb] if verb == "reset" => Ok(Scene::default()),
        _ => Err("usage: scene reset"),
    }
}

#[cfg(test)]
mod tests;
