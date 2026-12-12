#[derive(Debug, PartialEq, PartialOrd)]
pub struct Mafia {
    pub kills: u32,
}

#[partial_enum::variant(Role)]
impl Mafia {
    pub fn name(&self) -> String {
        format!("mafia ({} kills)", self.kills)
    }
    pub fn max_count() -> Option<u8> {
        Some(1)
    }
    pub fn is_evil(&self) -> bool {
        true
    }
}
