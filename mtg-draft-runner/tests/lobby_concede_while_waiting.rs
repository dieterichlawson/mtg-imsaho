//! CR 104.3a: "A player can concede the game at any time." At a hosted table
//! the person whose opponent holds the decision concedes on their own game
//! page, and the game ends there: the page could concede only in answer to a
//! question of its own, which is asked when the opponent passes them something.
#![cfg(unix)]

mod lobby_support;

use std::time::Duration;

use lobby_support::Server;

#[test]
fn a_concede_while_the_opponent_holds_the_decision_loses_that_game_and_no_other() {
    let mut server = Server::start("concede-waiting", "human,human",
        &["--pick-seconds", "1", "--build-seconds", "2", "--best-of", "3"]);
    let mut clients = [server.client(0), server.client(1)];
    let mut pages = lobby_support::game_pages(&server, &mut clients);
    let held = lobby_support::who_is_asked(&server, &mut pages);
    let concedes = 1 - held;
    pages[concedes].send(serde_json::json!({"type": "concede"}));
    let log = server.wait_for_log("Game over!", Duration::from_secs(60));
    let result = log.lines().find(|l| l.starts_with("Game over!")).unwrap();
    assert_eq!(result, format!("Game over! p{held} (Seat {held}) wins! (p{concedes} (Seat {concedes}) conceded)"), "{log}");

    // Game 2 is played: nobody has conceded it, so somebody is asked, and
    // says nothing.
    clients[held].view_until("game 1 on the score", Duration::from_secs(60),
        |v| v["matches"][0]["games"][0]["winner"] == held);
    lobby_support::who_is_asked(&server, &mut pages);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(server.log_text().matches("Game over!").count(), 1, "game 2 goes on:\n{}", server.log_text());
    server.type_line("quit");
}
