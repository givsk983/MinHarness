pub mod apps;
pub mod backend;
pub mod bridge;
pub mod dev_builder;
pub mod dex_analyzer;
pub mod geek;
pub mod killswitch;
pub mod local_docs;
pub mod pilot;
pub mod som;
pub mod types;
pub mod ui_tree;
pub mod usb_kvm;

pub use apps::AppEntry;
pub use backend::{DeviceBackend, DeviceConfig, ShellDeviceBackend, TextInputMode, TransportMode};
pub use bridge::VirtualDisplayInfo;
pub use dev_builder::DevConfig;
pub use killswitch::{spawn_volume_killswitch, KillSwitchHub};
pub use som::{format_som_legend, select_som_marks, SomMark, MAX_SOM_MARKS};
pub use types::{
    ActionCard, AndroidKey, Bounds, DeviceInfo, DisplayTarget, GuiAction, ScreenSize, TodoItem,
    UiNode, UiSnapshot, VDisplayFrameResult,
};
pub use ui_tree::{parse_ui_xml, parse_ui_xml_with_meta, ParsedUiTree, UiTreeOptions};
