//! The other side: calls through the tables as Windows makes them, for the tests of the provider.
use super::*;
use windows_sys::Win32::System::Ole::{
    SafeArrayGetElement, SafeArrayGetUBound, SafeArrayGetVartype,
};

/// A reference to an object, let go when dropped.
pub struct Held(*mut c_void);

// SAFETY: the objects of this file count atomically, and are asked from any thread.
unsafe impl Send for Held {}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: this reference is given away once.
        unsafe { let_go(self.0) };
    }
}

impl Held {
    pub fn new(element: Element) -> Self {
        Self(Object::hand_out(element, SIMPLE))
    }

    pub fn query(&self, id: &GUID) -> Answer<Self> {
        let mut out = self.0;
        // SAFETY: a living object, an id and a place for the pointer.
        let code = unsafe {
            let table = *self.0.cast::<*const IUnknown_Vtbl>();
            ((*table).QueryInterface)(self.0, id, &mut out)
        };
        assert_eq!(code == S_OK, !out.is_null());
        if code == S_OK {
            Ok(Self(out))
        } else {
            Err(code)
        }
    }

    /// The codes for a question without an id, and for one without a place for the answer.
    pub fn query_nothing(&self) -> (HRESULT, HRESULT) {
        let mut out = self.0;
        // SAFETY: a living object. Null is what is tested.
        unsafe {
            let table = *self.0.cast::<*const IUnknown_Vtbl>();
            (
                ((*table).QueryInterface)(self.0, std::ptr::null(), &mut out),
                ((*table).QueryInterface)(self.0, &IID_IUnknown, std::ptr::null_mut()),
            )
        }
    }

    /// What AddRef and Release say of the count.
    pub fn counts(&self) -> (u32, u32) {
        // SAFETY: a living object. The reference that is taken is given back.
        unsafe {
            let table = *self.0.cast::<*const IUnknown_Vtbl>();
            (((*table).AddRef)(self.0), ((*table).Release)(self.0))
        }
    }

    pub fn is(&self, other: &Self) -> bool {
        self.0 == other.0
    }

    pub fn pointer(&self) -> *mut c_void {
        self.0
    }

    pub fn as_theirs<T>(&self) -> Theirs<T> {
        Theirs(self.0, PhantomData)
    }
}

pub fn nobody<T>() -> Theirs<T> {
    Theirs(std::ptr::null_mut(), PhantomData)
}

pub fn flag(at: &mut BOOL) -> Flag {
    Flag(at)
}

/// An answer as the receiver reads it, which frees it.
pub(in super::super) trait See {
    type Seen;
    /// # Safety
    /// The answer came from a method that succeeded, and is read once.
    unsafe fn see(self) -> Self::Seen;
}

macro_rules! seen_as_it_is {
    ($($kind:ty),*) => {$(
        impl See for $kind {
            type Seen = Self;
            unsafe fn see(self) -> Self {
                self
            }
        }
    )*};
}
seen_as_it_is!(i32, f64);

impl See for UiaRect {
    type Seen = [f64; 4];
    unsafe fn see(self) -> [f64; 4] {
        [self.left, self.top, self.width, self.height]
    }
}

impl See for *mut c_void {
    type Seen = Option<Held>;
    unsafe fn see(self) -> Option<Held> {
        (!self.is_null()).then(|| Held(self))
    }
}

impl See for BSTR {
    type Seen = String;
    unsafe fn see(self) -> String {
        // SAFETY: a string that Windows allocated, freed after it is copied.
        unsafe {
            let text = self.take().unwrap();
            SysFreeString(self);
            text
        }
    }
}

pub enum List {
    None,
    Whole(Vec<i32>),
    Real(Vec<f64>),
    Objects(Vec<Held>),
}

impl See for *mut SAFEARRAY {
    type Seen = List;
    unsafe fn see(self) -> List {
        if self.is_null() {
            return List::None;
        }
        // SAFETY: an array of one dimension. Each element is copied by its kind, objects
        // with a reference of their own, and then the array is freed.
        unsafe {
            let (mut last, mut kind) = (0, 0);
            assert_eq!(SafeArrayGetUBound(self, 1, &mut last), S_OK);
            assert_eq!(SafeArrayGetVartype(self, &mut kind), S_OK);
            unsafe fn all<T: Clone>(array: *mut SAFEARRAY, last: i32, zero: T) -> Vec<T> {
                (0..=last)
                    .map(|i| {
                        let mut value = zero.clone();
                        let at = std::ptr::from_mut(&mut value).cast();
                        // SAFETY: the kind of the array is that of `zero`.
                        assert_eq!(unsafe { SafeArrayGetElement(array, &i, at) }, S_OK);
                        value
                    })
                    .collect()
            }
            let list = match kind {
                VT_I4 => List::Whole(all(self, last, 0)),
                VT_R8 => List::Real(all(self, last, 0.)),
                VT_UNKNOWN => {
                    let all = all(self, last, std::ptr::null_mut());
                    List::Objects(all.into_iter().map(Held).collect())
                }
                other => panic!("an array of {other}"),
            };
            assert_eq!(SafeArrayDestroy(self), S_OK);
            list
        }
    }
}

impl See for VARIANT {
    type Seen = Option<Value>;
    unsafe fn see(mut self) -> Option<Value> {
        // SAFETY: the field is that of the kind, and the variant is cleared once.
        unsafe {
            let v = self.Anonymous.Anonymous;
            let value = match v.vt {
                0 => None,
                VT_BOOL => Some(Value::Bool(v.Anonymous.boolVal != VARIANT_FALSE)),
                VT_I4 => Some(Value::Int(v.Anonymous.lVal)),
                VT_BSTR => Some(Value::Text(v.Anonymous.bstrVal.take().unwrap())),
                VT_UNKNOWN => Some(Value::NotSupported),
                other => panic!("a variant of {other}"),
            };
            VariantClear(&mut self);
            value
        }
    }
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn no_value() -> VARIANT {
    VARIANT::default()
}

pub fn asks_for_root_of(message: u32, lparam: isize) -> bool {
    asks_for_root(message, lparam)
}

pub fn guarded(work: impl FnOnce() -> Answer<()>) -> HRESULT {
    code(guard(work))
}

/// Asks through a table: `ask!(held, Table.method(arguments))`.
macro_rules! ask {
    ($held:expr, $table:ident.$method:ident($($arg:expr),*)) => {{
        let face = $held.query(&$table::ID).expect("the interface");
        // SAFETY: the table is that of the interface the object just named, the arguments
        // have its types, and there is a place for the answer.
        unsafe {
            let mut out = std::mem::zeroed();
            let table = *face.pointer().cast::<*const $table>();
            let code = ((*table).$method)(face.pointer() $(, $arg)*, &mut out);
            if code == 0 { Ok($crate::window::access::uia::com::client::See::see(out)) } else { Err(code) }
        }
    }};
}

/// As `ask!`, for a method without an answer. With `null`: for one whose place is missing.
macro_rules! tell {
    ($held:expr, $table:ident.$method:ident($($arg:expr),*)) => {{
        let face = $held.query(&$table::ID).expect("the interface");
        // SAFETY: the table is that of the interface the object just named, and the
        // arguments have its types.
        unsafe {
            let table = *face.pointer().cast::<*const $table>();
            ((*table).$method)(face.pointer() $(, $arg)*)
        }
    }};
    (null $held:expr, $table:ident.$method:ident($($arg:expr),*)) => {
        tell!($held, $table.$method($($arg,)* std::ptr::null_mut()))
    };
}
pub(in super::super) use {ask, tell};
