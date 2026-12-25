//! What Windows offers beside its apps: the pages of its settings, its tools, and the ways
//! to end a session. The launcher finds them like apps.

use super::symbol::Symbol;

/// What happens when an entry is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Opens a page of the Windows settings.
    Page(&'static str),
    /// Starts a tool of Windows, with these arguments.
    Tool(&'static str, &'static str),
    /// Copies the color of a pixel on the screen.
    PickColor,
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
}

impl Action {
    /// Whether a slip would cost work that is not saved.
    pub fn needs_confirmation(self) -> bool {
        matches!(self, Self::Restart | Self::ShutDown)
    }

    /// Whether it takes the user away from what they are doing.
    pub fn ends_session(self) -> bool {
        !matches!(self, Self::Page(_) | Self::Tool(..) | Self::PickColor)
    }

    /// The file of a tool that Windows can also start as an administrator. File Explorer
    /// never gets more rights, and neither does what only looks like a file.
    pub fn elevated(self) -> Option<&'static str> {
        match self {
            Self::Tool(file, "") if file != "explorer.exe" => {
                let kind = file.rsplit('.').next();
                matches!(kind, Some("exe" | "msc")).then_some(file)
            }
            _ => None,
        }
    }

    /// The name of its file, which many people type: `devmgmt` for the Device Manager.
    pub fn program(self) -> &'static str {
        match self {
            // With arguments, it is a program for something else.
            Self::Tool(file, "") => file.split('.').next().unwrap_or(file),
            _ => "",
        }
    }
}

/// Something that the launcher finds under its name, and under other words for it.
#[derive(Debug, PartialEq, Eq)]
pub struct SystemEntry {
    pub name: &'static str,
    /// In lowercase, and with a comma between them.
    words: &'static str,
    pub symbol: Symbol,
    pub action: Action,
}

impl SystemEntry {
    pub fn words(&self) -> impl Iterator<Item = &'static str> {
        self.words.split(", ").filter(|word| !word.is_empty())
    }

    /// Where the user knows it from. Nothing if the name says it all.
    pub fn place(&self) -> &'static str {
        match self.action {
            Action::Page(_) if self.name != SETTINGS => SETTINGS,
            Action::Tool(..) => "Windows Tools",
            _ => "",
        }
    }
}

impl SystemEntry {
    /// What will happen, for everything that does not simply open.
    pub fn effect(&self) -> &'static str {
        match self.action {
            Action::Page(_) => "",
            Action::Tool(..) => "Windows Tools",
            Action::PickColor => "Copies the color of a pixel on the screen",
            Action::Lock | Action::Sleep => "Your apps stay open",
            Action::SignOut | Action::Restart | Action::ShutDown => "Closes all apps",
        }
    }
}

const SETTINGS: &str = "Settings";

/// The dialog that Win+R opens, for `explorer.exe`.
pub const RUN_DIALOG: &str = "shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}";

const fn entry(
    name: &'static str,
    words: &'static str,
    symbol: Symbol,
    action: Action,
) -> SystemEntry {
    SystemEntry {
        name,
        words,
        symbol,
        action,
    }
}

const fn page(
    name: &'static str,
    words: &'static str,
    symbol: Symbol,
    address: &'static str,
) -> SystemEntry {
    entry(name, words, symbol, Action::Page(address))
}

const fn tool(
    name: &'static str,
    words: &'static str,
    symbol: Symbol,
    file: &'static str,
) -> SystemEntry {
    entry(name, words, symbol, Action::Tool(file, ""))
}

/// The names are those of Windows 11. What is also listed as an app has the same name
/// here, and only lends its words to it.
#[rustfmt::skip]
pub static CATALOG: &[SystemEntry] = &[
    // Network & internet
    page("Wi-Fi", "wifi, wlan, wireless network, internet", Symbol::Wifi(3), "ms-settings:network-wifi"),
    page("Known networks", "saved wifi, manage known networks, forget network, wifi password", Symbol::Key, "ms-settings:network-wifisettings"),
    page("Mobile hotspot", "hotspot, tethering, share internet, wifi sharing", Symbol::Hotspot, "ms-settings:network-mobilehotspot"),
    page("Airplane mode", "aeroplane, flight mode, radios", Symbol::Airplane, "ms-settings:network-airplanemode"),
    page("VPN", "virtual private network, tunnel", Symbol::Shield, "ms-settings:network-vpn"),
    page("Ethernet", "lan, cable, wired network", Symbol::Ethernet, "ms-settings:network-ethernet"),
    page("Network & internet", "ip address, connection, network status", Symbol::Globe, "ms-settings:network-status"),
    page("Proxy", "proxy server", Symbol::Globe, "ms-settings:network-proxy"),
    page("Data usage", "data limit, metered, bandwidth", Symbol::Activity, "ms-settings:datausage"),
    page("Advanced network settings", "network reset, network adapters, dns", Symbol::Ethernet, "ms-settings:network-advancedsettings"),
    // Bluetooth & devices
    page("Bluetooth", "bt, pair, pairing, add device, earbuds, headset", Symbol::Bluetooth, "ms-settings:bluetooth"),
    page("Cast", "miracast, wireless display, screen mirroring, mirror screen, smart tv", Symbol::Cast, "ms-settings:connecteddevices"),
    page("Printers & scanners", "print, scan", Symbol::Printer, "ms-settings:printers"),
    page("Mobile devices", "android, iphone, link phone", Symbol::Phone, "ms-settings:mobile-devices"),
    page("Cameras", "webcam", Symbol::Camera, "ms-settings:camera"),
    page("Mouse", "pointer speed, cursor speed, scroll speed, double click", Symbol::Mouse, "ms-settings:mousetouchpad"),
    page("Touchpad", "trackpad, gestures", Symbol::Touchpad, "ms-settings:devices-touchpad"),
    page("Pen & Windows Ink", "stylus, handwriting", Symbol::Pen, "ms-settings:pen"),
    page("AutoPlay", "autorun, removable drive, memory card", Symbol::Play, "ms-settings:autoplay"),
    page("USB", "usb notifications", Symbol::Usb, "ms-settings:usb"),
    // System
    page("Settings", "preferences, options", Symbol::Settings, "ms-settings:"),
    page("Display", "screen, monitor, resolution, change resolution, scale, refresh rate, hertz, hdr, orientation, rotate screen, brightness", Symbol::Monitor, "ms-settings:display"),
    page("Night light", "blue light, warm colors, eye strain", Symbol::Moon, "ms-settings:nightlight"),
    page("Graphics", "gpu, graphics card, variable refresh rate", Symbol::Chip, "ms-settings:display-advancedgraphics"),
    page("Sound", "audio, volume, output device, input device, speakers, microphone, headphones", Symbol::Volume(2), "ms-settings:sound"),
    page("Volume mixer", "app volume", Symbol::Sliders, "ms-settings:apps-volume"),
    page("Notifications", "do not disturb, dnd, alerts, banners", Symbol::Bell, "ms-settings:notifications"),
    page("Focus", "focus session, focus assist, quiet hours", Symbol::Focus, "ms-settings:quiethours"),
    page("Power & sleep", "screen timeout, sleep timer, power mode, best performance, turn off screen", Symbol::Bolt, "ms-settings:powersleep"),
    page("Battery", "battery saver, energy saver, battery usage, charge", Symbol::Battery, "ms-settings:batterysaver"),
    page("Storage", "disk space, free space, storage sense", Symbol::Drive, "ms-settings:storagesense"),
    page("Cleanup recommendations", "free up space, temporary files, junk, large files", Symbol::Bin, "ms-settings:storagerecommendations"),
    page("Multitasking", "snap windows, virtual desktops, alt tab", Symbol::Panes, "ms-settings:multitasking"),
    page("Activation", "product key, license, genuine", Symbol::Key, "ms-settings:activation"),
    page("Troubleshoot", "troubleshooter, fix problems, repair", Symbol::Wrench, "ms-settings:troubleshoot"),
    page("Recovery", "reset this pc, factory reset, reinstall windows, advanced startup, safe mode, bios, uefi", Symbol::History, "ms-settings:recovery"),
    page("Projecting to this PC", "receive screen", Symbol::Project, "ms-settings:project"),
    page("Remote Desktop", "rdp, remote access", Symbol::Monitor, "ms-settings:remotedesktop"),
    page("Clipboard", "clipboard history, copy, paste", Symbol::Clipboard, "ms-settings:clipboard"),
    page("About this PC", "specs, specifications, computer name, rename pc, ram, processor, windows version, system", Symbol::Info, "ms-settings:about"),
    page("Windows Update", "check for updates, updates, upgrade, patch", Symbol::Update, "ms-settings:windowsupdate"),
    page("Update history", "uninstall updates, installed updates", Symbol::History, "ms-settings:windowsupdate-history"),
    page("Windows Insider Program", "beta, preview builds, canary, dev channel", Symbol::Update, "ms-settings:windowsinsider"),
    // Apps
    page("Installed apps", "uninstall, remove app, remove program, apps & features, add or remove programs", Symbol::List, "ms-settings:appsfeatures"),
    page("Default apps", "default browser, file associations, open with", Symbol::Check, "ms-settings:defaultapps"),
    page("Startup apps", "autostart, startup programs, start with windows", Symbol::Play, "ms-settings:startupapps"),
    page("Optional features", "windows features, add a feature", Symbol::Blocks, "ms-settings:optionalfeatures"),
    // Personalization
    page("Personalization", "customize, appearance", Symbol::Brush, "ms-settings:personalization"),
    page("Background", "wallpaper, change wallpaper, desktop picture, slideshow", Symbol::Picture, "ms-settings:personalization-background"),
    page("Colors", "dark mode, light mode, accent color, transparency", Symbol::Drop, "ms-settings:personalization-colors"),
    page("Themes", "desktop icons, cursor theme", Symbol::Brush, "ms-settings:themes"),
    page("Lock screen", "screen saver, screensaver", Symbol::Lock, "ms-settings:lockscreen"),
    page("Start", "start menu", Symbol::Launcher, "ms-settings:personalization-start"),
    page("Taskbar", "system tray, notification area, taskbar icons, badges", Symbol::Dock, "ms-settings:taskbar"),
    page("Fonts", "install font, typeface", Symbol::Letters, "ms-settings:fonts"),
    page("Text input", "touch keyboard, emoji", Symbol::Keyboard, "ms-settings:personalization-textinput"),
    page("Dynamic Lighting", "rgb, led, keyboard light", Symbol::Brightness, "ms-settings:personalization-lighting"),
    // Accounts
    page("Your info", "account picture, profile picture, microsoft account, user name", Symbol::User, "ms-settings:yourinfo"),
    page("Email & accounts", "mail account, app accounts", Symbol::Mail, "ms-settings:emailandaccounts"),
    page("Sign-in options", "password, change password, pin, windows hello, fingerprint, face recognition, login, security key", Symbol::Key, "ms-settings:signinoptions"),
    page("Other users", "add user, guest, family, child account", Symbol::User, "ms-settings:otherusers"),
    page("Access work or school", "company account, organization, domain", Symbol::User, "ms-settings:workplace"),
    page("Windows Backup", "sync settings, back up", Symbol::History, "ms-settings:backup"),
    // Time & language
    page("Date & time", "clock, time zone, timezone, set time", Symbol::Clock, "ms-settings:dateandtime"),
    page("Language & region", "language pack, keyboard layout, input language, display language, country", Symbol::Globe, "ms-settings:regionlanguage"),
    page("Typing", "autocorrect, spell check, text suggestions", Symbol::Keyboard, "ms-settings:typing"),
    page("Speech", "voice, dictation, speech recognition", Symbol::Microphone, "ms-settings:speech"),
    // Gaming
    page("Game Mode", "gaming, fps", Symbol::Gamepad, "ms-settings:gaming-gamemode"),
    page("Game Bar", "xbox, controller button", Symbol::Gamepad, "ms-settings:gaming-gamebar"),
    page("Captures", "record screen, screen recording, game clips", Symbol::Camera, "ms-settings:gaming-gamedvr"),
    // Accessibility
    page("Accessibility", "ease of access", Symbol::Person, "ms-settings:easeofaccess"),
    page("Text size", "bigger text, larger font, font size", Symbol::Letters, "ms-settings:easeofaccess-display"),
    page("Visual effects", "animations, scrollbars, transparency effects", Symbol::Eye, "ms-settings:easeofaccess-visualeffects"),
    page("Mouse pointer and touch", "cursor size, pointer size, pointer color", Symbol::Pointer, "ms-settings:easeofaccess-mousepointer"),
    page("Magnifier", "zoom, enlarge screen", Symbol::Search, "ms-settings:easeofaccess-magnifier"),
    page("Color filters", "color blind, grayscale, black and white", Symbol::Contrast, "ms-settings:easeofaccess-colorfilter"),
    page("Contrast themes", "high contrast", Symbol::Contrast, "ms-settings:easeofaccess-highcontrast"),
    page("Narrator", "screen reader, read aloud", Symbol::Volume(2), "ms-settings:easeofaccess-narrator"),
    page("Captions", "subtitles, live captions", Symbol::Captions, "ms-settings:easeofaccess-closedcaptioning"),
    page("Sticky keys", "filter keys, toggle keys, print screen key", Symbol::Keyboard, "ms-settings:easeofaccess-keyboard"),
    // Privacy & security
    page("Privacy & security", "permissions, app permissions", Symbol::Shield, "ms-settings:privacy"),
    page("Windows Security", "defender, antivirus, virus, malware, firewall", Symbol::Shield, "windowsdefender:"),
    page("Location", "gps, location services", Symbol::Pin, "ms-settings:privacy-location"),
    page("Camera access", "camera permission, camera privacy, webcam privacy", Symbol::Camera, "ms-settings:privacy-webcam"),
    page("Microphone access", "microphone permission, microphone privacy, mic", Symbol::Microphone, "ms-settings:privacy-microphone"),
    page("Find my device", "lost laptop, track device", Symbol::Pin, "ms-settings:findmydevice"),
    page("Device encryption", "bitlocker, encrypt drive", Symbol::Lock, "ms-settings:deviceencryption"),
    page("For developers", "developer mode, sudo", Symbol::Terminal, "ms-settings:developers"),
    page("Diagnostics & feedback", "telemetry, diagnostic data", Symbol::Activity, "ms-settings:privacy-feedback"),
    page("Search permissions", "safesearch, search history, indexing", Symbol::Search, "ms-settings:search-permissions"),
    // Tools
    tool("Task Manager", "processes, end task, kill process", Symbol::Activity, "taskmgr.exe"),
    tool("Control Panel", "classic settings", Symbol::Sliders, "control.exe"),
    tool("Device Manager", "drivers, hardware", Symbol::Chip, "devmgmt.msc"),
    tool("Disk Management", "partition, format drive, drive letter, volumes", Symbol::Drive, "diskmgmt.msc"),
    tool("Event Viewer", "logs, error log", Symbol::List, "eventvwr.msc"),
    tool("Services", "background services", Symbol::Settings, "services.msc"),
    tool("Registry Editor", "regedit, registry", Symbol::Blocks, "regedit.exe"),
    entry("Environment Variables", "env, path variable, system variables, user variables", Symbol::Terminal, Action::Tool("rundll32.exe", "sysdm.cpl,EditEnvironmentVariables")),
    tool("Resource Monitor", "cpu usage, memory usage, disk activity, network activity", Symbol::Activity, "resmon.exe"),
    tool("Performance Monitor", "counters", Symbol::Activity, "perfmon.exe"),
    tool("System Information", "hardware info, bios version", Symbol::Info, "msinfo32.exe"),
    tool("System Configuration", "boot options, safe boot", Symbol::Settings, "msconfig.exe"),
    tool("Computer Management", "shared folders, local users", Symbol::Monitor, "compmgmt.msc"),
    tool("Task Scheduler", "scheduled tasks, automation", Symbol::Clock, "taskschd.msc"),
    tool("Snipping Tool", "screenshot, screen capture, snip", Symbol::Screenshot, "SnippingTool.exe"),
    tool("Programs and Features", "uninstall a program", Symbol::List, "appwiz.cpl"),
    tool("Network Connections", "adapter settings, change adapter options", Symbol::Ethernet, "ncpa.cpl"),
    tool("Power Options", "power plan, high performance, hibernate", Symbol::Bolt, "powercfg.cpl"),
    tool("Sound Control Panel", "recording devices, playback devices", Symbol::Speaker, "mmsys.cpl"),
    tool("Mouse Properties", "pointer precision, pointer scheme", Symbol::Pointer, "main.cpl"),
    tool("Disk Cleanup", "clean up, temporary files", Symbol::Bin, "cleanmgr.exe"),
    tool("Defragment and Optimize Drives", "defrag, trim", Symbol::Drive, "dfrgui.exe"),
    tool("Advanced system settings", "performance options, virtual memory, page file, remote settings", Symbol::Monitor, "SystemPropertiesAdvanced.exe"),
    tool("Create a restore point", "system restore, system protection", Symbol::History, "SystemPropertiesProtection.exe"),
    tool("Windows Defender Firewall with Advanced Security", "inbound rules, outbound rules, open port", Symbol::Shield, "wf.msc"),
    tool("User Account Control", "uac, admin approval", Symbol::Shield, "UserAccountControlSettings.exe"),
    tool("Windows Memory Diagnostic", "ram test, memory test", Symbol::Chip, "mdsched.exe"),
    tool("DirectX Diagnostic Tool", "directx version", Symbol::Chip, "dxdiag.exe"),
    tool("About Windows", "windows version, build number", Symbol::Info, "winver.exe"),
    tool("Internet Options", "internet properties", Symbol::Globe, "inetcpl.cpl"),
    tool("Character Map", "special characters, symbols", Symbol::Letters, "charmap.exe"),
    tool("On-Screen Keyboard", "virtual keyboard", Symbol::Keyboard, "osk.exe"),
    tool("Terminal", "command line, console, shell, powershell", Symbol::Terminal, "wt.exe"),
    tool("Command Prompt", "command line, console, dos", Symbol::Terminal, "cmd.exe"),
    tool("File Explorer", "this pc, my computer", Symbol::Folder, "explorer.exe"),
    entry("Recycle Bin", "trash, deleted files", Symbol::Bin, Action::Tool("explorer.exe", "shell:RecycleBinFolder")),
    entry("Run", "run dialog, run command", Symbol::Terminal, Action::Tool("explorer.exe", RUN_DIALOG)),
    entry("Pick color", "eyedropper, color picker, colour picker, hex color, screen color, pipette", Symbol::Eyedropper, Action::PickColor),
    // The session
    entry("Lock", "lock pc, lock computer", Symbol::Lock, Action::Lock),
    entry("Sleep", "suspend, standby", Symbol::Sleep, Action::Sleep),
    entry("Sign out", "log off, logoff, log out, logout, sign off", Symbol::SignOut, Action::SignOut),
    entry("Restart", "reboot, restart pc", Symbol::Restart, Action::Restart),
    entry("Shut down", "shutdown, power off, turn off pc, turn off computer", Symbol::ShutDown, Action::ShutDown),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    #[test]
    fn every_entry_has_its_own_name_and_action() {
        assert!(CATALOG.len() >= 65, "{}", CATALOG.len());
        let (mut names, mut actions) = (HashSet::new(), HashSet::new());
        for entry in CATALOG {
            let SystemEntry { name, action, .. } = entry;
            assert!(!name.is_empty() && name.trim() == *name, "{name:?}");
            assert!(names.insert(name.to_lowercase()), "{name} is there twice");
            assert!(actions.insert(format!("{action:?}")), "{name}: {action:?}");
        }
    }

    #[test]
    fn the_other_words_are_lowercase_and_say_something_new() {
        for entry in CATALOG {
            let name = entry.name.to_lowercase();
            let words: Vec<_> = entry.words().collect();
            assert!(!words.is_empty(), "{name}");
            for word in &words {
                assert_eq!(word.to_lowercase(), *word, "{name}");
                assert_eq!(word.trim(), *word, "{name}");
                assert!(!word.contains(','), "{name}: {word}");
                assert_ne!(*word, name, "the name itself is no other word");
            }
            let different: HashSet<_> = words.iter().collect();
            assert_eq!(different.len(), words.len(), "{name}");
        }
    }

    #[test]
    fn pages_have_an_address_and_tools_a_file() {
        let is_plain = |c: char| c.is_ascii_lowercase() || c == '-';
        for entry in CATALOG {
            match entry.action {
                Action::Page("windowsdefender:") => {}
                Action::Page(address) => {
                    let page = address.strip_prefix("ms-settings:").expect(entry.name);
                    assert!(page.chars().all(is_plain), "{address}");
                }
                Action::Tool(file, _) => {
                    let (stem, kind) = file.split_once('.').expect(entry.name);
                    assert!(["exe", "msc", "cpl"].contains(&kind), "{file}");
                    assert!(!stem.contains(['\\', '/', ' ']), "{file}");
                }
                _ => {}
            }
        }
    }

    #[test]
    fn the_eyedropper_has_many_names() {
        let entry = CATALOG
            .iter()
            .find(|entry| entry.action == Action::PickColor);
        let entry = entry.expect("it is there");
        assert_eq!((entry.name, entry.place()), ("Pick color", ""));
        assert_eq!(entry.symbol, Symbol::Eyedropper);
        let words: Vec<_> = entry.words().collect();
        for word in ["eyedropper", "color picker"] {
            assert!(words.contains(&word), "{word}");
        }
    }

    #[test]
    fn a_name_that_says_it_all_needs_no_place() {
        let place = |name: &str| {
            let entry = CATALOG.iter().find(|entry| entry.name == name);
            entry.unwrap().place()
        };
        assert_eq!(place("Mobile hotspot"), "Settings");
        assert_eq!(place("Device Manager"), "Windows Tools");
        assert_eq!(place("Settings"), "");
        assert_eq!(place("Restart"), "");
        assert_eq!(place("Lock"), "");
    }

    /// Reads the folders of this PC and changes nothing.
    #[test]
    fn every_tool_is_a_part_of_windows() {
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let aliases = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let folders = [
            windows.join("System32"),
            windows,
            aliases.join("Microsoft\\WindowsApps"),
        ];
        for entry in CATALOG {
            if let Action::Tool(file, _) = entry.action {
                let is_there = |folder: &PathBuf| folder.join(file).symlink_metadata().is_ok();
                assert!(folders.iter().any(is_there), "{file}");
            }
        }
    }

    #[test]
    fn programs_are_known_by_their_file() {
        let program = |name: &str| {
            let entry = CATALOG.iter().find(|entry| entry.name == name).unwrap();
            entry.action.program()
        };
        assert_eq!(program("Device Manager"), "devmgmt");
        assert_eq!(program("Registry Editor"), "regedit");
        // Many tools are started by the same program.
        assert_eq!(program("Environment Variables"), "");
        assert_eq!(program("Wi-Fi"), "");
        assert_eq!(program("Lock"), "");
    }

    #[test]
    fn only_what_costs_unsaved_work_needs_a_second_click() {
        let names = |is_wanted: fn(Action) -> bool| -> Vec<_> {
            let wanted = CATALOG.iter().filter(|entry| is_wanted(entry.action));
            wanted.map(|entry| entry.name).collect()
        };
        let confirmed = names(Action::needs_confirmation);
        assert_eq!(confirmed, ["Restart", "Shut down"]);
        let session = ["Lock", "Sleep", "Sign out", "Restart", "Shut down"];
        assert_eq!(names(Action::ends_session), session);
    }
}
