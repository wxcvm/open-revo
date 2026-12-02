//! Windows installed-program registrations; no command/path is accepted from the WebView.
use super::win::{self, Outcome, Stamp};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::HWND,
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};
use winreg::{
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
    RegKey,
};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const MAX_PER_VIEW: usize = 1600;
pub(super) const HELPER: &str = "--openrevo-desktop-uninstaller";
const ACCEPTED: i32 = 0;
const CANCELED: i32 = 1;
const FAILED: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    User,
    Machine,
    Machine32,
}

impl Scope {
    const ALL: [Self; 3] = [Self::User, Self::Machine, Self::Machine32];

    fn tag(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Machine => "machine",
            Self::Machine32 => "machine32",
        }
    }

    fn access(self) -> u32 {
        KEY_READ
            | match self {
                Self::User => 0,
                Self::Machine => KEY_WOW64_64KEY,
                Self::Machine32 => KEY_WOW64_32KEY,
            }
    }

    fn root(self) -> io::Result<RegKey> {
        let hive = if self == Self::User {
            HKEY_CURRENT_USER
        } else {
            HKEY_LOCAL_MACHINE
        };
        RegKey::predef(hive).open_subkey_with_flags(UNINSTALL, self.access())
    }

    fn item(self, root: &RegKey, subkey: &str) -> io::Result<RegKey> {
        root.open_subkey_with_flags(subkey, self.access())
    }
}

fn field(key: &RegKey, name: &str) -> String {
    key.get_value(name).unwrap_or_default()
}

fn flag(key: &RegKey, name: &str) -> bool {
    key.get_value::<u32, _>(name).is_ok_and(|n| n != 0)
}

fn stable_id(value: impl Serialize) -> String {
    let bytes = serde_json::to_vec(&value).expect("uninstall identity fields are serializable");
    format!("{:x}", Sha256::digest(bytes))
}

fn product_code(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 38
        && b.iter().enumerate().all(|(i, ch)| match i {
            0 => *ch == b'{',
            37 => *ch == b'}',
            9 | 14 | 19 | 24 => *ch == b'-',
            _ => ch.is_ascii_hexdigit(),
        })
}

fn valid_display(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}

fn registered_command(raw: &str) -> Option<(&str, &str)> {
    let raw = raw.trim();
    if raw.len() > 8192 || raw.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    // An entire absolute executable path is handed to Explorer, never a string
    // interpreted as a command. Keep quoted arguments with the original exe.
    let (path, rest) = if let Some(quoted) = raw.strip_prefix('"') {
        quoted.split_once('"')?
    } else {
        let mut ends = raw
            .as_bytes()
            .windows(4)
            .enumerate()
            .filter_map(|(i, suffix)| {
                let end = i + 4;
                (suffix.eq_ignore_ascii_case(b".exe")
                    && raw
                        .as_bytes()
                        .get(end)
                        .is_none_or(|c| c.is_ascii_whitespace()))
                .then_some(end)
            });
        let end = ends.next()?;
        // An unquoted string with two possible image boundaries is ambiguous.
        if ends.next().is_some() {
            return None;
        }
        raw.split_at(end)
    };
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    path.get(path.len().checked_sub(4)?..)?
        .eq_ignore_ascii_case(".exe")
        .then_some(())?;
    if path.contains(['"', '\t', '%', '*', '?', '<', '>', '|']) || !Path::new(path).is_absolute() {
        return None;
    }
    let stem = Path::new(path).file_name()?.to_str()?.to_ascii_lowercase();
    if matches!(
        stem.as_str(),
        "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "rundll32.exe"
            | "regsvr32.exe"
            | "mshta.exe"
            | "msiexec.exe"
            | "explorer.exe"
            | "control.exe"
            | "open-revo.exe"
    ) {
        return None;
    }
    Some((path, rest.trim()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Registration {
    scope: Scope,
    subkey: String,
    pub name: String,
    version: String,
    command: String,
}

#[derive(Clone)]
pub(super) struct Target {
    pub registration: Registration,
    pub image: PathBuf,
    args: String,
    stamp: Stamp,
    key: String,
}

fn is_removable(key: &RegKey, name: &str) -> bool {
    valid_display(name)
        && !flag(key, "NoRemove")
        && !flag(key, "SystemComponent")
        && field(key, "ParentKeyName").is_empty()
        && field(key, "ReleaseType").is_empty()
        && !name
            .to_ascii_lowercase()
            .replace(['-', ' '], "")
            .starts_with("openrevo")
}

fn read_target(scope: Scope, subkey: &str, key: &RegKey) -> Option<Target> {
    let name = field(key, "DisplayName");
    if !is_removable(key, &name) || flag(key, "WindowsInstaller") {
        return None;
    }
    let command = field(key, "UninstallString");
    let (image, args) = registered_command(&command)?;
    let image = win::checked_path(Path::new(image)).ok()?;
    let system = win::system_dir().ok()?;
    if win::child_of(&image, system.parent()?) {
        return None;
    }
    let args = args.to_owned();
    let stamp = executable(&image, 1 | 2 | 4).ok()?.1;
    let version = field(key, "DisplayVersion");
    let digest = stable_id((scope.tag(), subkey, &name, &version, &command, &stamp));
    Some(Target {
        registration: Registration {
            scope,
            subkey: subkey.into(),
            name,
            version,
            command,
        },
        image,
        args,
        stamp,
        key: format!("desktop:{digest}"),
    })
}

fn executable(path: &Path, share: u32) -> Outcome<(File, Stamp)> {
    let mut file = win::open_file(path, true, share).map_err(win::error)?;
    let stamp = win::file_info(&file)?.0;
    let mut signature = [0; 2];
    file.read_exact(&mut signature).map_err(win::error)?;
    if &signature != b"MZ" {
        return Err("卸载程序不是可核对的 Windows 可执行文件。".into());
    }
    Ok((file, stamp))
}

pub(super) fn valid_key(key: &str) -> bool {
    key.strip_prefix("desktop:")
        .is_some_and(|digest| digest.len() == 64 && digest.bytes().all(|ch| ch.is_ascii_hexdigit()))
}

#[derive(Serialize)]
pub(super) struct Row {
    entry_id: String,
    name: String,
    publisher: String,
    version: String,
    kind: &'static str,
    scope: &'static str,
    estimated_bytes: Option<u64>,
    removal_key: Option<String>,
}

pub(super) fn inventory() -> Outcome<(Vec<Row>, Vec<String>)> {
    win::as_user(|| {
        let mut rows = Vec::new();
        let mut issues = Vec::new();
        for scope in Scope::ALL {
            let root = match scope.root() {
                Ok(root) => root,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    issues.push(format!("读取桌面应用登记（{}）：{error}", scope.tag()));
                    continue;
                }
            };
            let mut names = root.enum_keys();
            for subkey in names.by_ref().take(MAX_PER_VIEW).flatten() {
                let Ok(key) = scope.item(&root, &subkey) else {
                    continue;
                };
                let name = field(&key, "DisplayName");
                if !valid_display(&name) || flag(&key, "SystemComponent") {
                    continue;
                }
                let removal_key = if flag(&key, "WindowsInstaller") {
                    (is_removable(&key, &name) && product_code(&subkey))
                        .then(|| format!("msi:{}:{subkey}", scope.tag()))
                } else {
                    read_target(scope, &subkey, &key).map(|target| target.key)
                };
                rows.push(Row {
                    entry_id: stable_id((scope.tag(), &subkey)),
                    name,
                    publisher: field(&key, "Publisher").chars().take(512).collect(),
                    version: field(&key, "DisplayVersion").chars().take(192).collect(),
                    kind: "desktop",
                    scope: scope.tag(),
                    estimated_bytes: key
                        .get_value::<u32, _>("EstimatedSize")
                        .ok()
                        .filter(|size| *size != 0)
                        .map(|size| u64::from(size) * 1024),
                    removal_key,
                });
            }
            if names.next().is_some() {
                issues.push(format!("应用登记超过范围限制（{}）。", scope.tag()));
            }
        }
        Ok((rows, issues))
    })
}

pub(super) fn select(id: &str, name: Option<&str>) -> Outcome<Target> {
    if !valid_key(id) || name.is_some_and(|n| !valid_display(n)) {
        return Err("没有有效的桌面卸载标识。".into());
    }
    win::as_user(|| {
        for scope in Scope::ALL {
            let Ok(root) = scope.root() else { continue };
            for subkey in root.enum_keys().take(MAX_PER_VIEW).flatten() {
                let Ok(key) = scope.item(&root, &subkey) else {
                    continue;
                };
                if name.is_some_and(|name| field(&key, "DisplayName") != name) {
                    continue;
                }
                if let Some(target) = read_target(scope, &subkey, &key).filter(|t| t.key == id) {
                    return Ok(target);
                }
            }
        }
        Err("软件登记或卸载程序已变化，请刷新清单后重新选择。".into())
    })
}

pub(super) fn launch(owner: usize, before: &Target) -> Outcome<bool> {
    if win::current_elevated()? {
        return match win::run_desktop_uninstaller_helper(HELPER, &before.key)? as i32 {
            ACCEPTED => Ok(true),
            CANCELED => Ok(false),
            code => Err(format!(
                "标准权限助手未提交卸载（{code}）；请确认登记未变化，或使用 Windows 卸载界面。"
            )),
        };
    }
    confirm_then_dispatch(owner, before)
}

fn confirm_then_dispatch(owner: usize, before: &Target) -> Outcome<bool> {
    let text = format!(
        "卸载 {}？\n\n登记的卸载程序：\n{}\n\n卸载程序可能同时移除本地数据。请保存工作并关闭此应用；完成后可在 OpenRevo 重新核对登记。",
        before.registration.name, before.image.display(),
    );
    if !win::confirm(owner, "确认 OpenRevo Windows 操作", &text) {
        return Ok(false);
    }
    dispatch_ordinary(owner, before).map(|()| true)
}

fn dispatch_ordinary(owner: usize, before: &Target) -> Outcome<()> {
    let now = select(&before.key, Some(&before.registration.name))?;
    if now.stamp != before.stamp || now.image != before.image {
        return Err("卸载程序已变化，未启动。".into());
    }
    start_verified_image(owner, &now)
}

fn start_verified_image(owner: usize, now: &Target) -> Outcome<()> {
    win::verify_account()?;
    if win::current_elevated()? {
        return Err("拒绝从管理员进程直接启动桌面卸载程序。".into());
    }
    // Block replacement until the Windows shell has seen the exact file.
    let _parents = win::pin_parents(&now.image)?;
    let (_file, stamp) = executable(&now.image, 1)?;
    if stamp != now.stamp || win::checked_path(&now.image)? != now.image {
        return Err("卸载程序已变化，未启动。".into());
    }
    let _apartment = win::Apartment::new()?;
    let file = win::wide(now.image.as_os_str());
    let args = win::wide(&now.args);
    let verb = win::wide("open");
    let cwd = win::wide(win::system_dir()?.as_os_str());
    let mut request = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND(owner as _),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        lpDirectory: PCWSTR(cwd.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut request) }
        .map_err(|error| format!("Windows 未接受卸载程序：{error}"))
}

pub(super) fn helper_entry() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(HELPER)) {
        return None;
    }
    let id = args.next();
    if args.next().is_some() {
        return Some(FAILED);
    }
    let run = || -> Outcome<bool> {
        if win::current_elevated()? {
            return Err("卸载帮助进程必须是标准权限。".into());
        }
        let id = id
            .as_deref()
            .and_then(std::ffi::OsStr::to_str)
            .ok_or("无效的安装登记标识。")?;
        let target = select(id, None)?;
        // The helper always supplies its own native confirmation, even if
        // invoked directly. A bare command-line ID cannot uninstall a program.
        confirm_then_dispatch(0, &target)
    };
    Some(match run() {
        Ok(true) => ACCEPTED,
        Ok(false) => CANCELED,
        Err(_) => FAILED,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Readback {
    Submitted,
    Removed,
    Changed,
}

impl Registration {
    pub(super) fn readback(&self) -> Outcome<Readback> {
        win::as_user(|| {
            let item = match self
                .scope
                .root()
                .and_then(|root| self.scope.item(&root, &self.subkey))
            {
                Ok(key) => key,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok(Readback::Removed)
                }
                Err(error) => return Err(format!("未能读取这条安装记录：{error}")),
            };
            if field(&item, "DisplayName") == self.name
                && field(&item, "DisplayVersion") == self.version
                && field(&item, "UninstallString") == self.command
            {
                Ok(Readback::Submitted)
            } else {
                Ok(Readback::Changed)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_parser_only_accepts_local_absolute_exe_candidates() {
        assert_eq!(
            registered_command(r#""C:\Program Files\Example\unins000.exe" /x "abc d""#),
            Some((r"C:\Program Files\Example\unins000.exe", r#"/x "abc d""#))
        );
        assert_eq!(
            registered_command(r"C:\Program Files\Example\Uninstall.exe /remove"),
            Some((r"C:\Program Files\Example\Uninstall.exe", "/remove"))
        );
        for bad in [
            "uninstaller.exe /x",
            r#"C:\App Folder\a.exe "C:\b.exe" C:\c.exe"#,
            r#"C:\App Folder\a.exe "C:\b.exe" C:\c.exe /x"#,
            r#""C:\Path\Remove.bat""#,
            r#""C:\Windows\system32\cmd.exe" /c test"#,
            r#""C:\Path\remove.exe"/x"#,
            r#"%LOCALAPPDATA%\remove.exe"#,
        ] {
            assert!(registered_command(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn row_and_command_identity_are_distinct_and_strict() {
        assert!(product_code("{0C174177-2281-4772-9059-E60B6FC48D22}"));
        assert!(!product_code("{0C174177-2281-4772-9059-E60B6FC48D2A-}"));
        let digest = stable_id(("user", "test", "old version"));
        assert_ne!(digest, stable_id(("user", "test", "new version")));
        assert_ne!(digest, stable_id(("machine", "test", "old version")));
        assert!(valid_key(&format!("desktop:{digest}")));
        assert!(!valid_key("desktop:../../test"));
    }

    #[test]
    #[ignore = "requires an explicitly compiled harmless Windows fixture; does not change the registry"]
    fn manager_live_desktop_fixture_launch() {
        use std::time::{Duration, Instant};

        let image = PathBuf::from(
            std::env::var_os("OPENREVO_TEST_UNINSTALL_FIXTURE")
                .expect("compile tools/desktop-removal-fixture.rs first"),
        );
        assert_eq!(
            image.file_name().and_then(|n| n.to_str()),
            Some("openrevo_uninstall_fixture.exe")
        );
        assert!(
            !win::current_elevated().unwrap(),
            "run the fixture at standard desktop integrity"
        );
        let marker = image.with_extension("started");
        assert!(!marker.exists(), "fixture must start fresh");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = Cleanup(marker.clone());
        let target = Target {
            registration: Registration {
                scope: Scope::User,
                subkey: String::new(),
                name: "Fixture".into(),
                version: String::new(),
                command: String::new(),
            },
            stamp: executable(&image, 1 | 2 | 4).unwrap().1,
            image,
            args: "--openrevo-removal-fixture".into(),
            key: String::new(),
        };
        start_verified_image(0, &target).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if std::fs::read_to_string(&marker).ok().as_deref() == Some("standard-user") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Windows did not start the standard-user fixture"
            );
            std::thread::sleep(Duration::from_millis(80));
        }
        eprintln!("Standard-user Windows process launch verified with a harmless GUI fixture.");
    }

    #[test]
    #[ignore = "requires interactive Windows; reads registry without launching"]
    fn manager_live_probe_desktop_uninstall() {
        let (rows, warnings) = inventory().unwrap();
        let targets: Vec<_> = rows
            .iter()
            .filter_map(|r| {
                r.removal_key
                    .as_ref()
                    .filter(|key| valid_key(key))
                    .map(|key| (key, &r.name))
            })
            .collect();
        assert!(!rows.is_empty());
        if let Some((id, name)) = targets.first() {
            let target = select(id, Some(name)).unwrap();
            assert_eq!(target.registration.readback().unwrap(), Readback::Submitted);
        }
        win::verify_account().unwrap();
        eprintln!(
            "Windows: {} desktop rows, {} native EXE targets, {} warnings; nothing launched",
            rows.len(),
            targets.len(),
            warnings.len()
        );
    }
}
