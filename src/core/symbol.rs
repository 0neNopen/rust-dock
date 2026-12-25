//! The names of all symbols. `ui::icons_vec` has their shapes.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Symbol {
    Launcher,
    /// Signal strength from 0 to 3.
    Wifi(u8),
    WifiOff,
    Bluetooth,
    BluetoothOff,
    /// Loudness from 0 to 3.
    Volume(u8),
    VolumeMuted,
    Brightness,
    Battery,
    Bolt,
    Leaf,
    /// The same without its vein, for a small badge.
    LeafBadge,
    Sliders,
    Screenshot,
    Settings,
    /// A cup of coffee.
    KeepAwake,
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
    Chevron,
    ChevronLeft,
    ChevronUp,
    /// An arrow to where one came from.
    Back,
    Bell,
    Search,
    Check,
    Play,
    Pause,
    Previous,
    Next,
    Music,
    Calculator,
    /// The web.
    Globe,
    Dock,
    /// A drop of glass.
    Drop,
    /// A second display behind the first one.
    Project,
    /// The next four show the PC on the left, and the second display on the right.
    PcScreen,
    Duplicate,
    Extend,
    SecondScreen,
    /// What can play sound.
    Speaker,
    Headphones,
    Monitor,
    /// What can be connected to the PC.
    Mouse,
    Keyboard,
    Gamepad,
    Phone,
    Laptop,
    Microphone,
    MicrophoneMuted,
    /// Shows what is hidden, and hides it again.
    Eye,
    EyeOff,
    // The next ones are for what the launcher finds.
    Hotspot,
    Airplane,
    Shield,
    Key,
    /// Devices that are wired together.
    Ethernet,
    /// A curve like that of the Task Manager.
    Activity,
    /// A screen that is sent to another one.
    Cast,
    Printer,
    Camera,
    Touchpad,
    Pen,
    Usb,
    Chip,
    Focus,
    Drive,
    /// Windows side by side.
    Panes,
    Wrench,
    /// A clock that runs backwards.
    History,
    Clipboard,
    Smiley,
    /// A face that is made of letters.
    Kaomoji,
    /// The Greek letter, for all signs that no keyboard has.
    Omega,
    /// It leads out of the dock.
    ArrowOut,
    Eyedropper,
    /// A needle that holds a note. It is filled as long as it does.
    Pushpin(bool),
    Info,
    Update,
    List,
    /// Parts, and room for another one.
    Blocks,
    Brush,
    Picture,
    Letters,
    User,
    Mail,
    Clock,
    /// The sign for accessibility.
    Person,
    Pointer,
    Contrast,
    Captions,
    Pin,
    Terminal,
    Folder,
    File,
    Bin,
    Moon,
    /// Two sheets.
    Copy,
    Plus,
}
