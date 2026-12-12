pub struct Vigilante {
    bullets: u8,
    shot_evil_player: bool,
}

impl Vigilante {
    pub fn new(bullets: u8) -> Self {
        Self { bullets, shot_evil_player: false }
    }
}

#[partial_enum::variant]
impl Vigilante {
    // Parameter names don't have to match the enum's.
    pub fn do_ability(&mut self, player: usize, is_evil: bool) {
        self.shoot(player, is_evil)
    }

    pub fn won(&self) -> bool {
        self.shot_evil_player
    }

    pub fn name(&self) -> &'static str {
        "Vigilante"
    }

    // A private helper: the generated code never sees it.
    fn shoot(&mut self, player: usize, is_evil: bool) {
        if self.bullets == 0 {
            return;
        }
        self.bullets -= 1;
        self.shot_evil_player |= is_evil;
        println!("Vigilante shot player {player}");
    }
}
