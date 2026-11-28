module zfixture : sim
use tidegarden.data.*
use tidegarden.model.*
use tidegarden.setup.new_game
use tidegarden.weather.shelter_at

fn start() {
    new_game()
    for (_, reef) in query(&Reef) {
        reef.durability = 10 + shelter_at(reef.cell)
    }
}
