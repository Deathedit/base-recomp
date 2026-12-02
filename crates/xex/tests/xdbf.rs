//! The title's XDBF (SPA) resource in a real XEX: achievements, strings and
//! icons. Set `RECOMP_XEX` to a default.xex (skipped when unset).

use xex::Xex;
use xex::xdbf::Xdbf;

#[test]
fn xdbf_from_a_real_xex() {
    let Ok(path) = std::env::var("RECOMP_XEX") else {
        eprintln!("skipping: RECOMP_XEX is not set");
        return;
    };
    let x = Xex::parse(&std::fs::read(&path).unwrap()).unwrap_or_else(|e| panic!("{path}: {e:#}"));
    let res = x.resources();
    for r in &res {
        eprintln!("resource {} at {:08X}, {} bytes", r.name, r.address, r.size);
    }
    if res.is_empty() {
        eprintln!("skipping: the XEX has no resources");
        return;
    }
    if let Some(e) = x.exec {
        let id = format!("{:08X}", e.title_id);
        if !res.iter().any(|r| r.name.eq_ignore_ascii_case(&id)) {
            eprintln!("note: no resource named after the title id {id}");
        }
    }
    let blob = x.xdbf().expect("the XEX has resources but none is XDBF");
    let db = Xdbf::parse(blob).unwrap();
    let title = db.title_name();
    assert!(title.as_deref().is_some_and(|t| !t.trim().is_empty()), "empty title name {title:?}");
    let raw = db.achievements().unwrap();
    let list = db.achievement_infos().unwrap();
    let total: u32 = list.iter().map(|a| a.gamerscore as u32).sum();
    eprintln!("title: {title:?}; {} achievements, {total} gamerscore", list.len());
    for a in &list {
        eprintln!(
            "  {:3} {:3}G image {:08X} {}{} - {} / {}",
            a.id,
            a.gamerscore,
            a.image_id,
            a.name,
            if a.secret { " (secret)" } else { "" },
            a.unachieved,
            a.description
        );
    }
    assert_eq!(raw.len(), list.len());
    assert_eq!(total, raw.iter().map(|a| a.gamerscore as u32).sum::<u32>());
    let mut ids: Vec<u16> = list.iter().map(|a| a.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), list.len(), "duplicate achievement ids");
    assert!(list.iter().all(|a| !a.name.is_empty()));
    for a in &list {
        let png = db.image(a.image_id as u64).unwrap_or_else(|| panic!("no image {:08X}", a.image_id));
        assert!(png.len() > 8 && &png[1..4] == b"PNG", "image {:08X} is not a PNG", a.image_id);
    }
}
