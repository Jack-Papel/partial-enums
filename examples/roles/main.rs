mod role_state;

use role_state::RoleState;
use role_state::vigilante::Vigilante;
use role_state::villager::Villager;

fn main() {
    let mut players: Vec<RoleState> = vec![
        Vigilante::new(1).into(),
        Villager.into(),
    ];

    for (i, player) in players.iter_mut().enumerate() {
        player.do_ability(i, true);
    }
    for player in &players {
        println!("{}: won = {}", player.name(), player.won());
    }
}
