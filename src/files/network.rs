use serde::{Deserialize, Serialize};

pub const GAME_PORT: u16 = 7777;
pub const RELIABLE_PORT: u16 = 8888;
pub const RELIABLE_MIN_CL: u32 = 415_558;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessMode {
    ThisPc,
    #[default]
    Lan,
    Internet,
}

impl AccessMode {
    pub fn description(self) -> &'static str {
        match self {
            Self::ThisPc => {
                "For playing on this computer. The server is asked to listen only on loopback."
            }
            Self::Lan => {
                "For players on the same local network. SatisHost does not change your router or firewall."
            }
            Self::Internet => {
                "For players on another network. Choosing this mode does not open any ports."
            }
        }
    }
}
