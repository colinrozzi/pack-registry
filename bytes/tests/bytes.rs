//! Finding pieces among peers that don't have them, send something else, go, or never answer

use packs_bytes::{ask, bytes, kept, put, sha256, Do, Frame, Frames, Offered, Seeking, PIECE};

fn peers(all: &[&str]) -> impl Fn(&str) -> Vec<String> {
    let all: Vec<String> = all.iter().map(|x| x.to_string()).collect();
    move |_| all.clone()
}

fn asks(todo: &[Do]) -> Vec<(&str, &str, u32)> {
    todo.iter().map(|d| if let Do::Ask { conn, hash, hops } = d { (conn.as_str(), hash.as_str(), *hops) } else { panic!("{d:?}") }).collect()
}

fn no(conn: &str, hash: &str) -> Do {
    Do::Answer { conn: conn.into(), hash: hash.into(), found: false }
}

#[test]
fn a_wrong_piece_is_dropped_and_asked_of_another_peer() {
    let h = sha256(b"right");
    let mut s = Seeking::default();
    s.want(&h, 1);
    assert_eq!(asks(&s.next(peers(&["a", "b"]))), [("a", h.as_str(), 1)]);
    assert_eq!(s.next(peers(&["a", "b"])), [], "asked once");
    assert_eq!(s.answered("a", &h, b"wrong".to_vec()), [Do::Wrong { conn: "a".into(), hash: h.clone() }]);
    assert_eq!(asks(&s.next(peers(&["a", "b"]))), [("b", h.as_str(), 1)]);
    assert_eq!(s.answered("b", &h, b"right".to_vec()), [Do::Keep { hash: h.clone(), data: b"right".to_vec() }]);
    assert_eq!(s.next(peers(&["a", "b"])), []);
    assert!(!s.nowhere(&h));
}

#[test]
fn a_piece_no_one_has_is_said_to_be_nowhere_once() {
    let h = sha256(b"x");
    let mut s = Seeking::default();
    for _ in 0..2 {
        s.want(&h, 1);
        assert_eq!(asks(&s.next(peers(&["a"]))).len(), 1, "wanted again, it's asked for again");
        assert_eq!(s.answered("a", &h, vec![]), []);
        assert_eq!(s.next(peers(&["a"])), []);
        assert!(s.nowhere(&h) && !s.nowhere(&h));
    }
}

#[test]
fn each_peer_is_asked_for_one_piece_at_a_time() {
    let mut hashes: Vec<String> = [b"1", b"2", b"3"].iter().map(|x| sha256(*x)).collect();
    hashes.sort();
    let mut s = Seeking::default();
    hashes.iter().for_each(|h| s.want(h, 0));
    assert_eq!(asks(&s.next(peers(&["a", "b"]))), [("a", hashes[0].as_str(), 0), ("b", hashes[1].as_str(), 0)]);
    // one that wasn't asked has no say
    assert_eq!(s.answered("b", &hashes[2], vec![]), []);
    s.answered("a", &hashes[0], vec![]);
    let next = s.next(peers(&["a", "b"]));
    assert_eq!(asks(&next), [("a", hashes[2].as_str(), 0)], "the first waits for b");
}

#[test]
fn one_that_goes_or_never_answers_is_passed_over() {
    let h = sha256(b"x");
    let mut s = Seeking::default();
    s.want(&h, 1);
    s.next(peers(&["a", "b", "c"]));
    s.closed("a");
    assert_eq!(asks(&s.next(peers(&["b", "c"]))), [("b", h.as_str(), 1)]);
    let mut ticks = 0;
    let next = loop {
        s.tick();
        ticks += 1;
        let next = s.next(peers(&["b", "c"]));
        if !next.is_empty() {
            break next;
        }
        assert!(ticks < 100);
    };
    assert_eq!(asks(&next), [("c", h.as_str(), 1)]);
    // late, but right
    assert_eq!(s.answered("b", &h, b"x".to_vec()).len(), 1);
    assert_eq!(s.answered("c", &h, vec![]), []);
    assert!(s.next(peers(&["b", "c"])).is_empty() && !s.nowhere(&h));
}

#[test]
fn a_piece_asked_for_through_a_node_is_not_asked_of_who_asked() {
    let h = sha256(b"x");
    let mut s = Seeking::default();
    s.want_for("a", &h, 0);
    s.want_for("b", &h, 0);
    assert_eq!(s.next(peers(&["a", "b"])), [no("a", &h), no("b", &h)]);
    assert!(!s.nowhere(&h), "this node didn't want it");
    s.want_for("a", &h, 0);
    assert_eq!(asks(&s.next(peers(&["a", "b"]))), [("b", h.as_str(), 0)]);
    let found = Do::Answer { conn: "a".into(), hash: h.clone(), found: true };
    assert_eq!(s.answered("b", &h, b"x".to_vec()), [Do::Keep { hash: h.clone(), data: b"x".to_vec() }, found]);
    // whoever asked has gone: it's no one's to seek
    s.want_for("a", &h, 0);
    s.closed("a");
    assert_eq!(s.next(peers(&["b"])), []);
}

#[test]
fn frames_come_apart_however_they_arrive() {
    let h = sha256(b"x");
    let piece = vec![b'\n'; PIECE];
    let sync = b"9\nsubscribe".to_vec();
    let all = [ask(&h, 1), sync.clone(), bytes(&h, &piece), bytes(&h, b""), b"5\nask x".to_vec()].concat();
    let want = || {
        let (hash, hash2, hash3) = (h.clone(), h.clone(), h.clone());
        vec![Frame::Ask { hash, hops: 1 }, Frame::Other(sync.clone()), Frame::Bytes { hash: hash2, data: piece.clone() }, Frame::Bytes { hash: hash3, data: vec![] }, Frame::Other(b"5\nask x".to_vec())]
    };
    for size in [1000, 65536, all.len()] {
        let mut f = Frames::default();
        assert_eq!(all.chunks(size).flat_map(|c| f.take(c)).collect::<Vec<_>>(), want());
    }
    let mut f = Frames::default();
    assert_eq!(f.take(&all[..70]).len() + all[70..].iter().take(200).flat_map(|b| f.take(&[*b])).count(), 2);
    // what's no frame goes on as it is, for ntwk-sync to refuse
    for bad in ["GET / HTTP/1.1\r\n", "99999999\nx", "x\n"] {
        assert_eq!(Frames::default().take(bad.as_bytes()), [Frame::Other(bad.into())]);
    }
}

/// Nodes in a ring, that each want a piece at the same moment. No clock ticks: nothing here is to need one.
/// Answers what each came to: whether it has the piece
fn ring(n: usize, with: Option<usize>, neighbours: impl Fn(usize) -> Vec<usize>) -> Vec<bool> {
    let h = sha256(b"x");
    let mut nodes: Vec<(Seeking, bool)> = (0..n).map(|i| (Seeking::default(), with == Some(i))).collect();
    let peers: Vec<Vec<String>> = (0..n).map(|i| neighbours(i).iter().map(|p| p.to_string()).collect()).collect();
    // from, to, and an ask with its hops or an answer with its data
    let mut wire: std::collections::VecDeque<(usize, usize, Result<u32, Vec<u8>>)> = Default::default();
    let mut out = |i: usize, todo: Vec<Do>, has: &mut bool, wire: &mut std::collections::VecDeque<_>| {
        for d in todo {
            match d {
                Do::Ask { conn, hops, .. } => wire.push_back((i, conn.parse().unwrap(), Ok(hops))),
                Do::Keep { .. } => *has = true,
                Do::Answer { conn, found, .. } => wire.push_back((i, conn.parse().unwrap(), Err(if found { b"x".to_vec() } else { vec![] }))),
                Do::Wrong { .. } => panic!("{d:?}"),
            }
        }
    };
    for (i, (s, has)) in nodes.iter_mut().enumerate().filter(|(_, (_, has))| !has) {
        s.want(&h, 1);
        let todo = s.next(|_| peers[i].clone());
        out(i, todo, has, &mut wire);
    }
    while let Some((from, i, said)) = wire.pop_front() {
        let (s, has) = &mut nodes[i];
        let todo = match said {
            Ok(_) if *has => vec![Do::Answer { conn: from.to_string(), hash: h.clone(), found: true }],
            Ok(0) => vec![no(&from.to_string(), &h)],
            Ok(hops) => {
                s.want_for(&from.to_string(), &h, hops - 1);
                vec![]
            }
            Err(data) => s.answered(&from.to_string(), &h, data),
        };
        out(i, todo, has, &mut wire);
        let todo = s.next(|_| peers[i].clone());
        out(i, todo, has, &mut wire);
    }
    nodes.iter_mut().map(|(s, has)| if *has { true } else { assert!(s.nowhere(&h), "one still waits"); false }).collect()
}

#[test]
fn nodes_that_want_the_same_at_once_do_not_wait_for_each_other() {
    for n in 2..6 {
        let around = |i: usize| vec![(i + 1) % n, (i + n - 1) % n];
        assert_eq!(ring(n, None, around), vec![false; n]);
        assert_eq!(ring(n, None, |i| (0..n).filter(|p| *p != i).collect()), vec![false; n]);
    }
    // two that know each other, and one that has it
    assert_eq!(ring(3, Some(2), |i| (0..3).filter(|p| *p != i).collect()), [true; 3]);
}

#[test]
fn a_peer_is_asked_what_it_offers_one_at_a_time_and_again_if_it_couldnt_say() {
    let (x, y) = (sha256(b"x"), sha256(b"y"));
    let mut o = Offered::default();
    o.offered("a", vec![x.clone(), y.clone()]);
    assert_eq!(o.free(), ["a"]);
    let first = o.next("a").unwrap();
    o.asking("a", first);
    assert!(o.free().is_empty(), "one at a time");
    assert_eq!((o.answered("b", &x, b"x"), o.answered("a", &y, b"y")), (None, None), "not asked");
    assert_eq!(o.answered("a", &x, b""), Some(false));
    assert_eq!(o.next("a"), Some(y.clone()));
    o.asking("a", y.clone());
    assert_eq!(o.answered("a", &y, b"not y"), Some(false));
    o.tick();
    assert_eq!((o.next("a"), o.next("a")), (Some(x.clone()), None), "one that lied isn't asked again");
    o.asking("a", x.clone());
    assert_eq!(o.answered("a", &x, b"x"), Some(true));
    o.tick();
    assert!(o.free().is_empty());
    o.offered("a", vec![x]);
    o.closed("a");
    assert!(o.free().is_empty());
}

/// In a store's words (store-ntwk's bytes/src/lib.rs)
#[test]
fn a_store_is_told_and_says_what_it_keeps() {
    let (h, p) = (sha256(b"all"), [sha256(b"a"), sha256(b"b")]);
    let said = format!("put {h} 65537 {} {}", p[0], p[1]);
    assert_eq!(put(&h, 65537, &p), format!("{}\n{said}", said.len()).into_bytes());
    assert_eq!(Frames::default().take(&kept(&h)), [Frame::Kept { hash: h }]);
    assert_eq!(Frames::default().take(b"6\nkept x"), [Frame::Other(b"6\nkept x".to_vec())]);
}
