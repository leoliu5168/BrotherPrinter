//! An Office made of paper: understands the calls that we make and writes down what it was told.
use super::dispatch::text_of;
use std::collections::BTreeMap;
use std::mem::ManuallyDrop;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use windows::core::{implement, Result, BSTR, GUID, PCWSTR};
use windows::Win32::Foundation::{DISP_E_EXCEPTION, DISP_E_UNKNOWNNAME, E_NOTIMPL, E_POINTER, RPC_E_CALL_REJECTED};
use windows::Win32::System::Com::{
    IDispatch, IDispatch_Impl, ITypeInfo, DISPATCH_FLAGS, DISPATCH_PROPERTYPUT, DISPPARAMS, EXCEPINFO,
};
use windows::Win32::System::Ole::DISPID_PROPERTYPUT;
use windows::Win32::System::Variant::VARIANT;

/// Everything that may be named in a call. A misspelt member or argument fails as in the original.
const NAMES: &[&str] = &[
    // Members.
    "ActiveWindow",
    "AutomationSecurity",
    "Close",
    "Count",
    "DisplayAlerts",
    "Documents",
    "EnableEvents",
    "ExportAsFixedFormat",
    "FullName",
    "HWND",
    "Item",
    "Open",
    "Options",
    "Presentations",
    "Quit",
    "SaveAs",
    "Saved",
    "ScreenUpdating",
    "UpdateLinksAtOpen",
    "UserControl",
    "Visible",
    "Workbooks",
    // Arguments, spelt as in the type libraries.
    "AddToMru",
    "AddToRecentFiles",
    "ConfirmConversions",
    "ExportFormat",
    "FileFormat",
    "FileName",
    "IgnorePrintAreas",
    "IgnoreReadOnlyRecommended",
    "NoEncodingDialog",
    "Notify",
    "OpenAfterExport",
    "OpenAfterPublish",
    "OpenAndRepair",
    "OptimizeFor",
    "OutputFileName",
    "Password",
    "PasswordDocument",
    "PasswordTemplate",
    "Quality",
    "Range",
    "ReadOnly",
    "SaveChanges",
    "Type",
    "Untitled",
    "UpdateLinks",
    "WithWindow",
    "WritePasswordDocument",
    "WriteResPassword",
];

#[derive(Default)]
struct State {
    log: Vec<String>,
    values: BTreeMap<String, i32>,
    documents: Vec<String>,
    rejections: u32,
    failing: Option<String>,
    blocking: Option<(String, Duration)>,
}

#[derive(Default)]
pub struct Fake(Mutex<State>);

impl Fake {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }
    pub fn application(self: &Arc<Self>) -> IDispatch {
        Part { office: self.clone(), document: None }.into()
    }
    pub fn log(&self) -> Vec<String> {
        self.state().log.clone()
    }
    pub fn documents(&self) -> Vec<String> {
        self.state().documents.clone()
    }
    pub fn set(&self, name: &str, value: i32) {
        self.state().values.insert(name.into(), value);
    }
    pub fn get(&self, name: &str) -> i32 {
        self.state().values[name]
    }
    pub fn user_opens(&self, path: &str) {
        self.state().documents.push(path.into());
    }
    pub fn reject_next(&self, calls: u32) {
        self.state().rejections = calls;
    }
    pub fn fail(&self, method: &str) {
        self.state().failing = Some(method.into());
    }
    pub fn block_in(&self, method: &str, time: Duration) {
        self.state().blocking = Some((method.into(), time));
    }
}

/// The application, which also plays its options and collections, or a document.
#[implement(IDispatch)]
struct Part {
    office: Arc<Fake>,
    document: Option<String>,
}

impl IDispatch_Impl for Part_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }

    fn GetTypeInfo(&self, _index: u32, _lcid: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }

    fn GetIDsOfNames(&self, _riid: *const GUID, names: *const PCWSTR, count: u32, lcid: u32, ids: *mut i32) -> Result<()> {
        assert_eq!(lcid, 0x409);
        let mut state = self.office.state();
        if state.rejections > 0 {
            state.rejections -= 1;
            return Err(RPC_E_CALL_REJECTED.into());
        }
        for i in 0..count as usize {
            // SAFETY: the caller passes `count` names and room for as many ids.
            unsafe {
                let name = (*names.add(i)).to_string()?;
                let id = NAMES.iter().position(|n| n.eq_ignore_ascii_case(&name)).ok_or(DISP_E_UNKNOWNNAME)?;
                *ids.add(i) = id as i32 + 1;
            }
        }
        Ok(())
    }

    fn Invoke(
        &self,
        member: i32,
        _riid: *const GUID,
        _lcid: u32,
        flags: DISPATCH_FLAGS,
        parameters: *const DISPPARAMS,
        result: *mut VARIANT,
        exception: *mut EXCEPINFO,
        _wrong: *mut u32,
    ) -> Result<()> {
        let name = NAMES[member as usize - 1];
        // SAFETY: the caller passes valid parameters. The arguments stay the caller's.
        let (named, values) = unsafe {
            let p = parameters.as_ref().ok_or(E_POINTER)?;
            let slice = |data: *mut VARIANT, n| if n == 0 { &[][..] } else { std::slice::from_raw_parts(data, n) };
            let named: Vec<i32> = (0..p.cNamedArgs as usize).map(|i| *p.rgdispidNamedArgs.add(i)).collect();
            (named, slice(p.rgvarg, p.cArgs as usize))
        };
        let texts: Vec<String> = values.iter().map(|v| text_of(v).unwrap()).collect();
        let argument =
            |wanted: &str| named.iter().position(|id| NAMES.get(*id as usize - 1) == Some(&wanted)).map(|i| texts[i].clone());

        let blocking = self.office.state().blocking.clone();
        let mut state = self.office.state();
        if state.failing.as_deref() == Some(name) {
            // SAFETY: the caller passes room for the details, whose strings become its own.
            unsafe {
                let details = exception.as_mut().ok_or(E_POINTER)?;
                details.scode = 0x800A_03EC_u32 as i32;
                details.bstrSource = ManuallyDrop::new(BSTR::from("Fake"));
                details.bstrDescription = ManuallyDrop::new(BSTR::from("it broke"));
            }
            return Err(DISP_E_EXCEPTION.into());
        }
        if flags == DISPATCH_PROPERTYPUT {
            assert_eq!(named, [DISPID_PROPERTYPUT]);
            assert!(result.is_null());
            let value = texts[0].parse().unwrap();
            state.log.push(format!("{name}={value}"));
            state.values.insert(name.into(), value);
            return Ok(());
        }

        let part = |document| VARIANT::from(IDispatch::from(Part { office: self.office.clone(), document }));
        let value = match name {
            "Options" | "Documents" | "Workbooks" | "Presentations" => part(None),
            "Count" => VARIANT::from(state.documents.len() as i32),
            // The only positional argument that there is.
            "Item" => part(Some(state.documents[texts[0].parse::<usize>().unwrap() - 1].clone())),
            "FullName" => VARIANT::from(self.document.as_deref().unwrap()),
            "Open" | "Close" | "Quit" | "ExportAsFixedFormat" | "SaveAs" => {
                let list: Vec<String> =
                    named.iter().zip(&texts).map(|(id, text)| format!(" {}={text}", NAMES[*id as usize - 1])).collect();
                state.log.push(format!("{name}{}", list.concat()));
                match name {
                    "Open" => {
                        let path = argument("FileName").unwrap();
                        assert!(std::path::Path::new(&path).is_file());
                        if std::fs::read(format!("{path}:Zone.Identifier")).is_ok() {
                            state.log.push("(downloaded)".into());
                        }
                        state.documents.push(path.clone());
                        part(Some(path))
                    }
                    "Close" => {
                        let gone = self.document.as_ref().unwrap();
                        state.documents.retain(|d| d != gone);
                        VARIANT::default()
                    }
                    "ExportAsFixedFormat" | "SaveAs" => {
                        drop(state);
                        if let Some((_, time)) = blocking.filter(|(method, _)| method == name) {
                            std::thread::sleep(time);
                        }
                        let path = argument("OutputFileName").or_else(|| argument("FileName")).unwrap();
                        std::fs::write(path, b"%PDF-1.7 fake").unwrap();
                        VARIANT::default()
                    }
                    _ => VARIANT::default(),
                }
            }
            _ => VARIANT::from(state.values.get(name).copied().unwrap_or(0)),
        };
        if !result.is_null() {
            // SAFETY: room for one value that becomes the caller's; what was there is empty.
            unsafe { result.write(value) };
        }
        Ok(())
    }
}
