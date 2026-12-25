//! Late-bound calls, the way a script would make them.
use super::argument_order;
use bp_types::{AppError, ErrorCode, Result};
use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::System::Com::{
    IDispatch, DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS, EXCEPINFO,
};
use windows::Win32::System::Ole::DISPID_PROPERTYPUT;
use windows::Win32::System::Variant::{VariantChangeTypeEx, VARENUM, VARIANT, VAR_CHANGE_FLAGS, VT_BSTR, VT_I4};

/// US English. Member names are English everywhere, and Excel rejects other locales with "old
/// format or invalid type library" when its language pack does not match.
const LOCALE: u32 = 0x0409;

/// "Busy, try again": RPC_E_CALL_REJECTED, RPC_E_SERVERCALL_RETRYLATER, VBA_E_IGNORE.
const BUSY: [i32; 3] = [0x8001_0001_u32 as i32, 0x8001_010A_u32 as i32, 0x800A_C472_u32 as i32];
/// DISP_E_EXCEPTION: the details are in the EXCEPINFO.
const EXCEPTION: i32 = 0x8002_0009_u32 as i32;

/// How calls behave while Office is busy. Shared by all objects of one application.
pub struct Calls<'a> {
    patience: Cell<Duration>,
    /// Asked before every call and every retry.
    check: Cell<Option<&'a dyn Fn() -> Result<()>>>,
}

impl<'a> Calls<'a> {
    pub fn new(patience: Duration, check: &'a dyn Fn() -> Result<()>) -> Self {
        Self { patience: Cell::new(patience), check: Cell::new(Some(check)) }
    }

    /// From now on calls are made even though the caller has given up.
    pub fn clean_up(&self, patience: Duration) {
        self.patience.set(patience);
        self.check.set(None);
    }

    fn retry<T>(&self, name: &str, mut call: impl FnMut() -> std::result::Result<T, Failure>) -> Result<T> {
        let begun = Instant::now();
        let mut pause = Duration::from_millis(25);
        loop {
            if let Some(check) = self.check.get() {
                check()?;
            }
            match call() {
                Ok(value) => return Ok(value),
                Err(f) if BUSY.contains(&f.code) && begun.elapsed() < self.patience.get() => {
                    std::thread::sleep(pause);
                    pause = (pause * 2).min(Duration::from_millis(250));
                }
                Err(f) => {
                    let code = if BUSY.contains(&f.code) { ErrorCode::Busy } else { ErrorCode::Internal };
                    return Err(AppError::new(code, format!("{name}: {:#010x} {}", f.code, f.text.trim())));
                }
            }
        }
    }
}

struct Failure {
    code: i32,
    text: String,
}

impl From<windows::core::Error> for Failure {
    fn from(e: windows::core::Error) -> Self {
        Self { code: e.code().0, text: e.message() }
    }
}

#[derive(Clone)]
pub struct Object<'a> {
    dispatch: IDispatch,
    calls: &'a Calls<'a>,
}

impl<'a> Object<'a> {
    pub fn new(dispatch: IDispatch, calls: &'a Calls<'a>) -> Self {
        Self { dispatch, calls }
    }

    /// An object-valued property or, with an argument, an item of a collection.
    pub fn object(&self, name: &str, index: Option<i32>) -> Result<Object<'a>> {
        let value =
            self.invoke(name, DISPATCH_PROPERTYGET | DISPATCH_METHOD, index.into_iter().map(VARIANT::from).collect(), &[])?;
        self.adopt(name, &value)
    }

    pub fn number(&self, name: &str) -> Result<i32> {
        let value = self.invoke(name, DISPATCH_PROPERTYGET, vec![], &[])?;
        let value = convert(&value, VT_I4).map_err(|e| wrong_type(name, &e))?;
        // SAFETY: the conversion has made this the valid member.
        Ok(unsafe { value.Anonymous.Anonymous.Anonymous.lVal })
    }

    pub fn text(&self, name: &str) -> Result<String> {
        let value = self.invoke(name, DISPATCH_PROPERTYGET, vec![], &[])?;
        text_of(&value).map_err(|e| wrong_type(name, &e))
    }

    pub fn put(&self, name: &str, value: impl Into<VARIANT>) -> Result<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, vec![value.into()], &[]).map(drop)
    }

    pub fn call(&self, name: &str, named: &[(&str, VARIANT)]) -> Result<VARIANT> {
        self.invoke(name, DISPATCH_METHOD, vec![], named)
    }

    /// A method that returns an object.
    pub fn open(&self, name: &str, named: &[(&str, VARIANT)]) -> Result<Object<'a>> {
        let value = self.call(name, named)?;
        self.adopt(name, &value)
    }

    fn adopt(&self, name: &str, value: &VARIANT) -> Result<Object<'a>> {
        // Takes a reference of its own; `value` gives up its one when dropped.
        IDispatch::try_from(value).map(|d| Object::new(d, self.calls)).map_err(|e| wrong_type(name, &e))
    }

    fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, positional: Vec<VARIANT>, named: &[(&str, VARIANT)]) -> Result<VARIANT> {
        // The member and its named arguments are looked up in one go.
        let names: Vec<HSTRING> = std::iter::once(name).chain(named.iter().map(|(n, _)| *n)).map(HSTRING::from).collect();
        let pointers: Vec<PCWSTR> = names.iter().map(|n| PCWSTR(n.as_ptr())).collect();
        let mut ids = vec![0i32; names.len()];
        self.calls.retry(name, || {
            // SAFETY: `names` outlives the call, and `ids` has one slot for each of them.
            unsafe {
                self.dispatch.GetIDsOfNames(&GUID::zeroed(), pointers.as_ptr(), pointers.len() as u32, LOCALE, ids.as_mut_ptr())
            }
            .map_err(Failure::from)
        })?;

        let put = flags == DISPATCH_PROPERTYPUT;
        let mut named_ids = if put { vec![DISPID_PROPERTYPUT] } else { ids.split_off(1) };
        // The variants stay ours: Invoke reads them, and dropping the vector frees them.
        let mut arguments = argument_order(positional, named.iter().map(|(_, v)| v.clone()).collect());
        let parameters = DISPPARAMS {
            rgvarg: arguments.as_mut_ptr(),
            rgdispidNamedArgs: named_ids.as_mut_ptr(),
            cArgs: arguments.len() as u32,
            cNamedArgs: named_ids.len() as u32,
        };
        self.calls.retry(name, || {
            let mut value = VARIANT::default();
            let mut exception = EXCEPINFO::default();
            // SAFETY: `parameters` points into the two vectors above. A property has no result to
            // write; `value` and `exception` are fresh for each attempt and freed by us.
            let result = unsafe {
                self.dispatch.Invoke(
                    ids[0],
                    &GUID::zeroed(),
                    LOCALE,
                    flags,
                    &parameters,
                    (!put).then_some(&mut value),
                    Some(&mut exception),
                    None,
                )
            };
            let details = describe(exception);
            match result {
                Ok(()) => Ok(value),
                Err(e) if e.code().0 == EXCEPTION => Err(details),
                Err(e) => Err(e.into()),
            }
        })
    }
}

fn convert(value: &VARIANT, kind: VARENUM) -> windows::core::Result<VARIANT> {
    let mut converted = VARIANT::default();
    // SAFETY: both are initialised, and `converted` frees what it receives.
    unsafe { VariantChangeTypeEx(&mut converted, value, LOCALE, VAR_CHANGE_FLAGS(0), kind) }?;
    Ok(converted)
}

pub fn text_of(value: &VARIANT) -> windows::core::Result<String> {
    let value = convert(value, VT_BSTR)?;
    // SAFETY: the conversion has made this the valid member.
    Ok(unsafe { &value.Anonymous.Anonymous.Anonymous.bstrVal }.to_string())
}

/// Takes over the strings, which the callee leaves to us.
fn describe(mut exception: EXCEPINFO) -> Failure {
    if let Some(fill) = exception.pfnDeferredFillIn {
        // SAFETY: the callee asks to be called with the structure it was given.
        let _ = unsafe { fill(&mut exception) };
    }
    let EXCEPINFO { bstrSource, bstrDescription, bstrHelpFile, scode, wCode, .. } = exception;
    let [source, text, _help] = [bstrSource, bstrDescription, bstrHelpFile].map(ManuallyDrop::into_inner);
    let code = if scode != 0 { scode } else { i32::from(wCode) };
    Failure { code, text: format!("{source} {text}") }
}

fn wrong_type(name: &str, e: &windows::core::Error) -> AppError {
    AppError::new(ErrorCode::Internal, format!("{name}: unexpected value ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::com::Apartment;
    use windows::Win32::System::Com::{CLSIDFromProgID, CoCreateInstance, CLSCTX_INPROC_SERVER};

    /// Scripting objects are part of every Windows and are called exactly like Office.
    fn create(prog_id: &str) -> IDispatch {
        // SAFETY: called with COM initialised.
        unsafe {
            let clsid = CLSIDFromProgID(&HSTRING::from(prog_id)).unwrap();
            CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER).unwrap()
        }
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn calls_methods_and_properties() {
        let _com = Apartment::enter().unwrap();
        let go = || Ok(());
        let calls = Calls::new(Duration::from_secs(1), &go);

        let dictionary = Object::new(create("Scripting.Dictionary"), &calls);
        dictionary.put("CompareMode", 1).unwrap();
        assert_eq!(dictionary.number("CompareMode").unwrap(), 1);
        // Positional arguments arrive in the order they were written.
        let add = vec![VARIANT::from("key"), VARIANT::from("中文")];
        dictionary.invoke("Add", DISPATCH_METHOD, add, &[]).unwrap();
        assert_eq!(dictionary.number("Count").unwrap(), 1);
        let item = dictionary.invoke("Item", DISPATCH_PROPERTYGET, vec![VARIANT::from("KEY")], &[]).unwrap();
        assert_eq!(text_of(&item).unwrap(), "中文");

        // Named ones find their parameter whatever their order.
        let files = Object::new(create("Scripting.FileSystemObject"), &calls);
        let path = files.call("BuildPath", &[("Name", "b.txt".into()), ("Path", r"C:\a".into())]).unwrap();
        assert_eq!(text_of(&path).unwrap(), r"C:\a\b.txt");
        let drives = files.object("Drives", None).unwrap();
        assert!(drives.number("Count").unwrap() > 0);

        let missing = files.open("GetFile", &[("FilePath", r"C:\no\such\file".into())]).err().unwrap();
        assert_eq!(missing.code, ErrorCode::Internal);
        assert!(missing.detail.starts_with("GetFile: 0x800a00"), "{missing}");
        assert!(files.number("NoSuchMember").unwrap_err().detail.contains("0x80020006"));
        assert!(files.call("BuildPath", &[("NoSuchArgument", 1.into())]).is_err());
        // Not an object.
        assert!(files.open("BuildPath", &[("Name", "b".into()), ("Path", "a".into())]).is_err());
    }

    #[test]
    #[ignore = "needs Windows; run by the Windows CI job"]
    fn retries_while_busy_and_stops_when_told() {
        let go = || Ok(());
        let calls = Calls::new(Duration::from_millis(200), &go);
        let busy = || Failure { code: BUSY[0], text: String::new() };

        let mut attempts = 0;
        let third = calls.retry("x", || {
            attempts += 1;
            if attempts < 3 {
                Err(busy())
            } else {
                Ok(attempts)
            }
        });
        assert_eq!(third.unwrap(), 3);
        assert_eq!(calls.retry("x", || Err::<(), _>(busy())).unwrap_err().code, ErrorCode::Busy);

        let stop = || Err(AppError::cancelled());
        let calls = Calls::new(Duration::from_secs(60), &stop);
        assert_eq!(calls.retry("x", || Err::<(), _>(busy())).unwrap_err().code, ErrorCode::Cancelled);
        calls.clean_up(Duration::from_millis(50));
        assert!(calls.retry("x", || Ok(())).is_ok());
    }
}
