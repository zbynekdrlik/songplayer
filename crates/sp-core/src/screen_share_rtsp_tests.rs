use super::*;

fn on() -> RtspStatus {
    RtspStatus {
        enabled: true,
        address: Some(address("10.77.9.21", "4711")),
        ..RtspStatus::default()
    }
}

#[test]
fn the_steps_name_the_whole_address_with_the_pin() {
    let steps = steps_sk(Some(&on()));
    assert_eq!(steps.len(), 5);
    assert!(steps[2].ends_with(" rtsp://tv:4711@10.77.9.21:8554/tv"));
    assert!(status_line_sk(Some(&on())).ends_with("Postup na ňom:"));
}

#[test]
fn without_an_address_there_are_no_steps_and_the_line_says_why() {
    let off = RtspStatus::default();
    let starting = RtspStatus {
        enabled: true,
        ..RtspStatus::default()
    };
    let failed = RtspStatus {
        reason: Some("port".into()),
        ..starting.clone()
    };
    for s in [None, Some(&off), Some(&starting), Some(&failed)] {
        assert!(steps_sk(s).is_empty());
    }
    assert_eq!(status_line_sk(None), "Android: stav sa načítava…");
    assert!(status_line_sk(Some(&off)).contains("vypnuté"));
    assert!(status_line_sk(Some(&starting)).contains("spúšťa"));
    assert!(status_line_sk(Some(&failed)).contains("nedá prijímať"));
}
