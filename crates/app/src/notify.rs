//! Toasts under the app's own name: an AppUserModelID set on the process, a Start-menu shortcut that
//! carries it together with the CLSID of a COM activator, and that activator, so a click still
//! reaches the app after the toast went to the Action Center (or launches it when it was closed).
//! Without the shortcut (dev runs, or it could not be written) toasts fall back to PowerShell's id
//! and a click works while the toast object lives in this process.

use crate::runtime::{post, UiMsg};

/// The app's AppUserModelID (the Electron app was `hr.kulen.mymux`).
pub const AUMID: &str = "hr.kulen.mymux.rust";

/// What a toast (or one of its buttons) does when clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastAction {
    /// Bring the window up, showing the session if it is still open.
    Open(Option<String>),
    /// Apply the staged update and start again.
    Restart,
    /// Open a page in the default browser.
    Page(String),
}

impl ToastAction {
    /// The activation arguments Windows hands back on a click.
    pub fn to_args(&self) -> String {
        match self {
            Self::Open(None) => "open".into(),
            Self::Open(Some(s)) => format!("open:{s}"),
            Self::Restart => "restart".into(),
            Self::Page(url) => format!("page:{url}"),
        }
    }

    pub fn parse(args: &str) -> Self {
        let args = args.trim();
        if args == "restart" {
            Self::Restart
        } else if let Some(url) = args.strip_prefix("page:").filter(|u| u.starts_with("https://")) {
            Self::Page(url.to_string())
        } else {
            Self::Open(args.strip_prefix("open:").filter(|s| !s.is_empty()).map(str::to_string))
        }
    }
}

fn dispatch(action: ToastAction) {
    match action {
        ToastAction::Open(sid) => post(UiMsg::Reveal(sid)),
        ToastAction::Restart => post(UiMsg::RestartForUpdate),
        ToastAction::Page(url) => crate::browser::open_path(&url),
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The toast's XML: a title, a line of text, what a click does and optional buttons.
pub fn toast_xml(title: &str, body: &str, click: &ToastAction, buttons: &[(String, ToastAction)]) -> String {
    let actions = if buttons.is_empty() {
        String::new()
    } else {
        let b: String = buttons
            .iter()
            .map(|(label, a)| format!(r#"<action content="{}" arguments="{}" activationType="foreground"/>"#, xml_escape(label), xml_escape(&a.to_args())))
            .collect();
        format!("<actions>{b}</actions>")
    };
    format!(
        r#"<toast launch="{}" activationType="foreground"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{actions}</toast>"#,
        xml_escape(&click.to_args()),
        xml_escape(title),
        xml_escape(body)
    )
}

/// Arguments of this launch that belong in the shortcut (the COM server flag does not).
pub fn shortcut_args(args: &[String]) -> String {
    args.iter()
        .filter(|a| !a.eq_ignore_ascii_case("-Embedding") && !a.eq_ignore_ascii_case("/Embedding"))
        .map(|a| if a.contains(' ') && !a.starts_with('"') { format!("\"{a}\"") } else { a.clone() })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The shortcut's file name: `mymux.lnk`, unless that one belongs to another exe (the Electron app).
pub fn shortcut_name(existing_target: Option<&std::path::Path>, exe: &std::path::Path) -> &'static str {
    match existing_target {
        Some(t) if !t.as_os_str().eq_ignore_ascii_case(exe.as_os_str()) => "mymux (Rust).lnk",
        _ => "mymux.lnk",
    }
}

/// Shows a toast; a click runs `click`, the buttons their own actions.
pub fn show(body: &str, click: ToastAction, buttons: Vec<(String, ToastAction)>) {
    #[cfg(windows)]
    {
        let xml = toast_xml("mymux", body, &click, &buttons);
        std::thread::spawn(move || {
            if let Err(e) = win::show(&xml) {
                tracing::warn!("notification not shown: {e:?}");
            }
        });
    }
}

/// Sets the process identity and, in the background, the shortcut and the COM activator.
/// Release builds only, unless MYMUX_TOAST_IDENTITY is set (to try it from a dev build) or COM
/// started this process to deliver a click (`-Embedding`), which it waits for.
pub fn init() {
    #[cfg(windows)]
    if !cfg!(debug_assertions) || std::env::var_os("MYMUX_TOAST_IDENTITY").is_some() || std::env::args().any(|a| a.eq_ignore_ascii_case("-Embedding")) {
        win::init();
    }
}

#[cfg(windows)]
mod win {
    use super::{dispatch, ToastAction, AUMID};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use windows::core::{implement, Interface, HSTRING, PCWSTR};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager};
    use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER};
    use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_ToastActivatorCLSID};
    use windows::Win32::System::Com::StructuredStorage::{InitPropVariantFromCLSID, PropVariantClear, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Notifications::{INotificationActivationCallback, INotificationActivationCallback_Impl, NOTIFICATION_USER_INPUT_DATA};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{IShellLinkW, SHStrDupW, SetCurrentProcessExplicitAppUserModelID, ShellLink};
    use windows_core::{GUID, IUnknown, Ref, BOOL};

    /// CLSID of the toast activator (also in the shortcut and under HKCU\Software\Classes\CLSID).
    const ACTIVATOR: GUID = GUID::from_u128(0x5c1e7f4a_2b9d_4e63_a8f1_93d0b6c27e15);

    /// The shortcut and the activator are in place, so toasts can use the app's own id.
    static READY: AtomicBool = AtomicBool::new(false);
    /// Fallback toasts stay referenced, so their click handlers keep working.
    static KEPT: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());

    #[implement(INotificationActivationCallback)]
    struct Activator;

    impl INotificationActivationCallback_Impl for Activator_Impl {
        fn Activate(&self, _app: &PCWSTR, args: &PCWSTR, _data: *const NOTIFICATION_USER_INPUT_DATA, _count: u32) -> windows_core::Result<()> {
            let args = if args.is_null() { String::new() } else { unsafe { args.to_string() }.unwrap_or_default() };
            dispatch(ToastAction::parse(&args));
            Ok(())
        }
    }

    #[implement(IClassFactory)]
    struct Factory;

    impl IClassFactory_Impl for Factory_Impl {
        fn CreateInstance(&self, outer: Ref<'_, IUnknown>, iid: *const GUID, object: *mut *mut core::ffi::c_void) -> windows_core::Result<()> {
            if object.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe { *object = std::ptr::null_mut() };
            if outer.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let unk: IUnknown = Activator.into();
            unsafe { unk.query(iid, object).ok() }
        }
        fn LockServer(&self, _lock: BOOL) -> windows_core::Result<()> {
            Ok(())
        }
    }

    pub fn init() {
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(AUMID));
        }
        // COM work on a thread of its own in the multithreaded apartment; the UI thread is the webview's STA.
        std::thread::spawn(|| unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
            let factory: IClassFactory = Factory.into();
            if let Err(e) = CoRegisterClassObject(&ACTIVATOR, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE) {
                tracing::warn!("toast activator not registered: {e:?}");
                return;
            }
            match register() {
                Ok(()) => READY.store(true, Ordering::SeqCst),
                Err(e) => tracing::warn!("toast identity not set up: {e:?}"),
            }
            // The class object lives as long as this apartment has a thread.
            loop {
                std::thread::park();
            }
        });
    }

    fn start_menu() -> Option<PathBuf> {
        Some(dirs::data_dir()?.join(r"Microsoft\Windows\Start Menu\Programs"))
    }

    /// The shortcut with the app id and activator CLSID, and the activator's LocalServer32 key.
    unsafe fn register() -> windows_core::Result<()> {
        let exe = std::env::current_exe().map_err(|_| windows_core::Error::from(E_POINTER))?;
        let argv: Vec<String> = std::env::args().skip(1).collect();
        let args = super::shortcut_args(&argv);
        let dir = start_menu().ok_or_else(|| windows_core::Error::from(E_POINTER))?;
        let name = super::shortcut_name(link_target(&dir.join("mymux.lnk")).as_deref(), &exe);
        let path = dir.join(name);
        let stamp = format!("{AUMID}|{}|{args}|{name}", exe.display());
        if !path.exists() || crate::storage::get("mymux.toastIdentity").as_deref() != Some(stamp.as_str()) {
            write_link(&path, &exe, &args)?;
            let clsid = format!(r"Software\Classes\CLSID\{{{ACTIVATOR:?}}}\LocalServer32");
            let cmd: Vec<u16> = format!("\"{}\" {args}", exe.display()).trim_end().encode_utf16().chain([0]).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(clsid), PCWSTR::null(), REG_SZ.0, Some(cmd.as_ptr().cast()), (cmd.len() * 2) as u32).ok()?;
            crate::storage::set("mymux.toastIdentity", &stamp);
        }
        Ok(())
    }

    /// Where an existing shortcut points.
    unsafe fn link_target(path: &Path) -> Option<PathBuf> {
        if !path.exists() {
            return None;
        }
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path.as_os_str()), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }

    unsafe fn write_link(path: &Path, exe: &Path, args: &str) -> windows_core::Result<()> {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        link.SetArguments(&HSTRING::from(args))?;
        if let Some(dir) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
        }
        link.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0)?;
        let store: IPropertyStore = link.cast()?;
        // The string must come from the COM allocator (a Rust buffer corrupts the heap at Commit);
        // it is left to the store, a few bytes once per shortcut write.
        let id = SHStrDupW(&HSTRING::from(AUMID))?;
        let pv = PROPVARIANT {
            Anonymous: PROPVARIANT_0 { Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 { vt: VT_LPWSTR, Anonymous: PROPVARIANT_0_0_0 { pwszVal: id }, ..Default::default() }) },
        };
        store.SetValue(&PKEY_AppUserModel_ID, &pv)?;
        let mut clsid = InitPropVariantFromCLSID(&ACTIVATOR)?;
        store.SetValue(&PKEY_AppUserModel_ToastActivatorCLSID, &clsid)?;
        let _ = PropVariantClear(&mut clsid);
        store.Commit()?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(path.as_os_str()), true)
    }

    pub fn show(xml: &str) -> windows_core::Result<()> {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        if READY.load(Ordering::SeqCst) {
            // Clicks come through the COM activator, from the Action Center too.
            return ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast);
        }
        toast.Activated(&TypedEventHandler::new(|_, args: windows_core::Ref<'_, windows_core::IInspectable>| {
            let args = args.as_ref().and_then(|a| a.cast::<ToastActivatedEventArgs>().ok()).and_then(|a| a.Arguments().ok()).map(|a| a.to_string()).unwrap_or_default();
            dispatch(ToastAction::parse(&args));
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe"))?.Show(&toast)?;
        let mut kept = KEPT.lock().unwrap();
        kept.push(toast);
        // Old toasts are long gone from the Action Center.
        if kept.len() > 50 {
            kept.remove(0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn round_trips_activation_arguments() {
        for a in [ToastAction::Open(None), ToastAction::Open(Some("s1".into())), ToastAction::Restart, ToastAction::Page("https://github.com/x".into())] {
            assert_eq!(ToastAction::parse(&a.to_args()), a);
        }
        // Anything unexpected just brings the window up; pages must be https.
        assert_eq!(ToastAction::parse("page:file:///c:/x"), ToastAction::Open(None));
        assert_eq!(ToastAction::parse(""), ToastAction::Open(None));
    }

    #[test]
    fn builds_escaped_toast_xml_with_buttons() {
        let xml = toast_xml("mymux", "a < b & \"c\"", &ToastAction::Open(Some("s&1".into())), &[("Restart".into(), ToastAction::Restart)]);
        assert!(xml.contains(r#"launch="open:s&amp;1""#));
        assert!(xml.contains("<text>a &lt; b &amp; &quot;c&quot;</text>"));
        assert!(xml.contains(r#"<action content="Restart" arguments="restart" activationType="foreground"/>"#));
        assert!(!toast_xml("t", "b", &ToastAction::Restart, &[]).contains("<actions>"));
    }

    #[test]
    fn keeps_profile_args_and_avoids_the_electron_shortcut() {
        let args = vec!["--user-data=C:\\My Data".to_string(), "-Embedding".to_string()];
        assert_eq!(shortcut_args(&args), "\"--user-data=C:\\My Data\"");
        let exe = Path::new(r"C:\Apps\mymux-rust\mymux.exe");
        assert_eq!(shortcut_name(None, exe), "mymux.lnk");
        assert_eq!(shortcut_name(Some(Path::new(r"c:\apps\MYMUX-RUST\mymux.exe")), exe), "mymux.lnk");
        assert_eq!(shortcut_name(Some(Path::new(r"C:\Apps\mymux\mymux.exe")), exe), "mymux (Rust).lnk");
    }
}
