pub mod apps;
pub mod backend;
pub mod bridge;
pub mod geek;
pub mod killswitch;
pub mod types;
pub mod ui_tree;

pub use apps::AppEntry;
pub use backend::{DeviceBackend, DeviceConfig, ShellDeviceBackend, TextInputMode, TransportMode};
pub use killswitch::{spawn_volume_killswitch, KillSwitchHub};
pub use types::{AndroidKey, Bounds, DeviceInfo, GuiAction, ScreenSize, UiNode, UiSnapshot};
pub use ui_tree::{parse_ui_xml, parse_ui_xml_with_meta, ParsedUiTree, UiTreeOptions};
