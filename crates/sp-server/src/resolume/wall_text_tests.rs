//! #451: the wall's words, command by command, beside Arena's own copy.

use super::*;

fn line(en: &str, sk: Option<&str>, suppress_en: bool) -> ResolumeCommand {
    ResolumeCommand::ShowSubtitles {
        en: en.to_string(),
        next_en: format!("{en} next"),
        sk: sk.map(str::to_string),
        next_sk: sk.map(|sk| format!("{sk} next")),
        suppress_en,
    }
}

fn words(title: Option<&str>, lines: [&str; 4]) -> WallText {
    let [line, next_line, line_sk, next_line_sk] = lines.map(str::to_string);
    WallText {
        title: title.map(str::to_string),
        line,
        next_line,
        line_sk,
        next_line_sk,
    }
}

#[test]
fn the_title_and_the_lines_come_and_go_apart() {
    let title = ResolumeCommand::ShowTitle {
        song: "Way Maker".into(),
        artist: "Sinach".into(),
    };
    let steps = [
        (title, words(Some("Way Maker - Sinach"), [""; 4])),
        (
            line("You are here", Some("Si tu"), false),
            words(
                Some("Way Maker - Sinach"),
                ["You are here", "You are here next", "Si tu", "Si tu next"],
            ),
        ),
        (
            ResolumeCommand::HideTitle,
            words(
                None,
                ["You are here", "You are here next", "Si tu", "Si tu next"],
            ),
        ),
        (
            ResolumeCommand::Resync {
                title: Some("Oceans".into()),
            },
            words(
                Some("Oceans"),
                ["You are here", "You are here next", "Si tu", "Si tu next"],
            ),
        ),
        (
            ResolumeCommand::HideSubtitles,
            words(Some("Oceans"), [""; 4]),
        ),
        (
            line("In the video", Some("Vo videu"), true),
            words(Some("Oceans"), ["", "", "Vo videu", "Vo videu next"]),
        ),
        (
            line("No Slovak", None, false),
            words(Some("Oceans"), ["No Slovak", "No Slovak next", "", ""]),
        ),
        (
            ResolumeCommand::RefreshMapping,
            words(Some("Oceans"), ["No Slovak", "No Slovak next", "", ""]),
        ),
        (
            ResolumeCommand::Resync { title: None },
            words(None, ["No Slovak", "No Slovak next", "", ""]),
        ),
    ];
    let mut now = WallText::default();
    for (cmd, expected) in steps {
        now = now.after(&cmd);
        assert_eq!(now, expected, "after {cmd:?}");
    }
}

#[test]
fn a_song_with_no_name_shows_no_title() {
    let cmd = ResolumeCommand::ShowTitle {
        song: String::new(),
        artist: String::new(),
    };
    assert_eq!(WallText::default().after(&cmd).title, None);
}

/// Arena gets every command as before; the words wake a reader only when
/// they differ, and who comes later reads the present ones.
#[tokio::test]
async fn arena_gets_every_command_and_a_reader_every_change() {
    let (host, mut arena) = mpsc::channel(8);
    let (full, _full_rx) = mpsc::channel(1);
    let (commands, rx) = mpsc::channel(8);
    let (wall, mut reader) = watch::channel(WallText::default());
    for _ in 0..2 {
        commands.send(line("One", None, false)).await.unwrap();
    }
    drop(commands);
    forward_commands(vec![full, host], wall.clone(), rx).await;
    for _ in 0..2 {
        assert!(matches!(
            arena.try_recv(),
            Ok(ResolumeCommand::ShowSubtitles { .. })
        ));
    }
    assert!(reader.has_changed().unwrap());
    assert_eq!(reader.borrow_and_update().line, "One");
    assert_eq!(wall.subscribe().borrow().line, "One", "who comes later");

    let (commands, rx) = mpsc::channel(8);
    commands.send(line("One", None, false)).await.unwrap();
    drop(commands);
    forward_commands(Vec::new(), wall, rx).await;
    // The sender is gone with the task: an unchanged text is no wake before it.
    assert!(reader.has_changed().is_err());
    assert_eq!(reader.borrow().line, "One");
}

#[tokio::test]
async fn the_registry_forwards_with_no_host_set_up() {
    let registry = ResolumeRegistry::new();
    let mut reader = registry.wall_text();
    let (commands, rx) = mpsc::channel(8);
    let task = tokio::spawn(registry.forward(rx));
    commands.send(line("Alone", None, false)).await.unwrap();
    reader.changed().await.unwrap();
    assert_eq!(reader.borrow().line, "Alone");
    drop(commands);
    task.await.unwrap();
}
