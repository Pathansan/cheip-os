//! The layout of the live tiles home (ctl_tiles, ui/tiles.slint): which app
//! has a tile, how big, and where on a grid of small squares. Plain data, no
//! interface: every rule about packing, moving and resizing is here

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Small,
    Medium,
    Wide,
    Large,
}

impl Size {
    /// Width and height in small squares
    pub fn cells(self) -> (i32, i32) {
        match self {
            Size::Small => (1, 1),
            Size::Medium => (2, 2),
            Size::Wide => (4, 2),
            Size::Large => (4, 4),
        }
    }

    pub fn code(self) -> i32 {
        self as i32
    }

    pub fn from_code(c: i32) -> Option<Size> {
        [Size::Small, Size::Medium, Size::Wide, Size::Large].into_iter().find(|s| s.code() == c)
    }

    /// The next one of the resize button: bigger, and from the biggest to small
    pub fn next(self) -> Size {
        Size::from_code(self.code() + 1).unwrap_or(Size::Small)
    }
}

/// A pinned tile, without a place
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub id: String,
    pub size: Size,
}

/// A tile on a grid of some width
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub id: String,
    pub size: Size,
    pub x: i32,
    pub y: i32,
}

impl Placed {
    fn hits(&self, o: &Placed) -> bool {
        let ((w, h), (ow, oh)) = (self.size.cells(), o.size.cells());
        self.x < o.x + ow && o.x < self.x + w && self.y < o.y + oh && o.y < self.y + h
    }

    fn bottom(&self) -> i32 {
        self.y + self.size.cells().1
    }
}

fn free(t: &Placed, others: &[Placed]) -> bool {
    !others.iter().any(|o| o.hits(t))
}

fn fits(t: &Placed, cols: i32) -> bool {
    t.x >= 0 && t.y >= 0 && t.x + t.size.cells().0 <= cols
}

pub fn rows(v: &[Placed]) -> i32 {
    v.iter().map(Placed::bottom).max().unwrap_or(0)
}

/// Every tile of `list` on a grid `cols` wide, in the list's order. A tile
/// keeps the place it had (`stored`) while that is still right for its size;
/// a new one goes where there is room at the end, or, with no places stored at
/// all, they fill the grid from the top
pub fn arrange(list: &[Tile], stored: &[Placed], cols: i32) -> Vec<Placed> {
    let mut out: Vec<Placed> = Vec::with_capacity(list.len());
    for t in list {
        if let Some(p) = stored.iter().find(|p| p.id == t.id && p.size == t.size) {
            if fits(p, cols) && free(p, &out) {
                out.push(p.clone());
            }
        }
    }
    let known = !out.is_empty();
    for t in list {
        if out.iter().any(|p| p.id == t.id) {
            continue;
        }
        let (w, h) = t.size.cells();
        let from = if known { (rows(&out) - h).max(0) } else { 0 };
        let mut p = Placed { id: t.id.clone(), size: t.size, x: 0, y: from };
        while !free(&p, &out) {
            p.x += 1;
            if p.x + w > cols {
                p.x = 0;
                p.y += 1;
            }
        }
        out.push(p);
    }
    collapse(&mut out);
    out.sort_by_key(|p| list.iter().position(|t| t.id == p.id));
    out
}

/// Rows with nothing in them close up
pub fn collapse(v: &mut [Placed]) {
    for y in (0..rows(v)).rev() {
        if !v.iter().any(|p| p.y <= y && y < p.bottom()) {
            for p in v.iter_mut().filter(|p| p.y > y) {
                p.y -= 1;
            }
        }
    }
}

/// `moved` stays where it is, the others make room: into the place it left
/// (`from`) when they fit there as they are, else downwards
fn make_room(v: &[Placed], moved: &Placed, from: Option<&Placed>) -> Vec<Placed> {
    let mut done: Vec<Placed> = vec![moved.clone()];
    let mut rest: Vec<Placed> = v.iter().filter(|p| p.id != moved.id).cloned().collect();
    rest.sort_by_key(|p| (p.y, p.x));
    if let Some(from) = from {
        let (mw, mh) = moved.size.cells();
        let mut i = 0;
        while i < rest.len() {
            let p = &rest[i];
            let (w, h) = p.size.cells();
            let inside = p.x >= moved.x && p.y >= moved.y && p.x + w <= moved.x + mw && p.y + h <= moved.y + mh;
            if inside {
                let to = Placed { x: from.x + p.x - moved.x, y: from.y + p.y - moved.y, ..p.clone() };
                let others: Vec<Placed> = rest.iter().filter(|o| o.id != p.id && !o.hits(moved)).cloned().collect();
                if free(&to, &done) && free(&to, &others) {
                    done.push(to);
                    rest.remove(i);
                    continue;
                }
            }
            i += 1;
        }
    }
    for mut p in rest {
        while !free(&p, &done) {
            p.y += 1;
        }
        done.push(p);
    }
    done.sort_by_key(|p| v.iter().position(|o| o.id == p.id));
    done
}

/// The layout with tile `id` at `x`, `y` (kept inside the grid), always worked
/// out from the layout before the drag so that passing over tiles leaves no
/// trace. The order of the list does not change
pub fn move_to(v: &[Placed], id: &str, x: i32, y: i32, cols: i32) -> Vec<Placed> {
    let Some(old) = v.iter().find(|p| p.id == id) else { return v.to_vec() };
    let (w, _) = old.size.cells();
    let moved = Placed { x: x.clamp(0, (cols - w).max(0)), y: y.clamp(0, rows(v)), ..old.clone() };
    make_room(v, &moved, Some(old))
}

pub fn resize(v: &[Placed], id: &str, size: Size, cols: i32) -> Vec<Placed> {
    let Some(old) = v.iter().find(|p| p.id == id) else { return v.to_vec() };
    let moved = Placed { size, x: old.x.min((cols - size.cells().0).max(0)), ..old.clone() };
    let mut out = make_room(v, &moved, None);
    collapse(&mut out);
    out
}

/// The tiles as they are read, line by line: what another grid width starts from
pub fn order(v: &[Placed]) -> Vec<Tile> {
    let mut v: Vec<&Placed> = v.iter().collect();
    v.sort_by_key(|p| (p.y, p.x));
    v.into_iter().map(|p| Tile { id: p.id.clone(), size: p.size }).collect()
}

/// The first start: the live ones in good sizes, then the other apps of the
/// home as small tiles. `dock` and `grid` are the apps of the icon home
pub fn first(dock: &[String], grid: &[String]) -> Vec<Tile> {
    const TOTAL: usize = 20;
    let has = |id: &str| id.starts_with("tile:") || dock.iter().chain(grid).any(|a| a == id);
    let big = |id: &str| match id {
        "phone" | "messages" | "weather" | "tile:photos" | "mail" | "music" => Some(Size::Medium),
        "clock" | "calendar" => Some(Size::Wide),
        _ => None,
    };
    let mut small: Vec<&String> = Vec::new();
    for a in dock.iter().chain(grid) {
        if big(a).is_none() && !small.contains(&a) {
            small.push(a);
        }
    }
    let mut small = small.into_iter();
    let mut out: Vec<Tile> = Vec::new();
    let add = |out: &mut Vec<Tile>, ids: &[&str]| {
        for id in ids.iter().filter(|i| has(i)) {
            out.push(Tile { id: id.to_string(), size: big(id).unwrap_or(Size::Small) });
        }
    };
    add(&mut out, &["phone", "messages", "clock", "weather", "tile:photos"]);
    for a in small.by_ref().take(3) {
        out.push(Tile { id: a.clone(), size: Size::Small });
    }
    add(&mut out, &["tile:battery", "calendar", "mail", "music"]);
    for a in small {
        if out.len() >= TOTAL {
            break;
        }
        out.push(Tile { id: a.clone(), size: Size::Small });
    }
    out
}

/// The tile that turns next, after `last`, among those that have something on
/// their other side
pub fn next_turn(can: &[bool], last: i32) -> Option<usize> {
    let n = can.len();
    (1..=n).map(|k| ((last.max(-1) + 1) as usize + k - 1) % n).find(|i| can[*i])
}

// One tile per line, the id last: it may hold anything but a line break

pub fn write_list(v: &[Tile]) -> String {
    v.iter().map(|t| format!("{} {}", t.size.code(), t.id)).collect::<Vec<_>>().join("\n")
}

pub fn read_list(s: &str) -> Vec<Tile> {
    let mut out: Vec<Tile> = Vec::new();
    for l in s.lines() {
        let Some((size, id)) = l.split_once(' ') else { continue };
        let Some(size) = size.parse().ok().and_then(Size::from_code) else { continue };
        if !id.is_empty() && !out.iter().any(|t| t.id == id) {
            out.push(Tile { id: id.into(), size });
        }
    }
    out
}

pub fn write_places(v: &[Placed]) -> String {
    v.iter().map(|p| format!("{} {} {} {}", p.size.code(), p.x, p.y, p.id)).collect::<Vec<_>>().join("\n")
}

pub fn read_places(s: &str) -> Vec<Placed> {
    s.lines()
        .filter_map(|l| {
            let mut p = l.splitn(4, ' ');
            let size = Size::from_code(p.next()?.parse().ok()?)?;
            let (x, y) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?);
            let id = p.next()?;
            // a place far down would only be a broken file
            (0..64).contains(&x).then_some(())?;
            (0..4000).contains(&y).then_some(())?;
            Some(Placed { id: id.into(), size, x, y })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, size: Size) -> Tile {
        Tile { id: id.into(), size }
    }
    fn at(v: &[Placed], id: &str) -> (i32, i32) {
        v.iter().find(|p| p.id == id).map(|p| (p.x, p.y)).unwrap()
    }
    fn sound(v: &[Placed], cols: i32) {
        for (i, a) in v.iter().enumerate() {
            assert!(fits(a, cols), "{a:?} is outside {cols} columns");
            assert!(!v[i + 1..].iter().any(|b| a.hits(b)), "{a:?} covers another: {v:?}");
        }
    }

    #[test]
    fn tiles_fill_the_grid_from_the_top() {
        let l = [t("a", Size::Medium), t("b", Size::Medium), t("c", Size::Wide), t("d", Size::Small), t("e", Size::Small)];
        let v = arrange(&l, &[], 4);
        sound(&v, 4);
        assert_eq!((at(&v, "a"), at(&v, "b"), at(&v, "c")), ((0, 0), (2, 0), (0, 2)));
        assert_eq!((at(&v, "d"), at(&v, "e")), ((0, 4), (1, 4)));
        // six columns: the small ones fill the gap beside the first two
        let v = arrange(&l, &[], 6);
        sound(&v, 6);
        assert_eq!((at(&v, "d"), at(&v, "e")), ((4, 0), (5, 0)));
    }

    #[test]
    fn places_are_kept_and_a_new_tile_goes_to_the_end() {
        let l = [t("a", Size::Medium), t("b", Size::Medium)];
        let mut v = arrange(&l, &[], 4);
        v = move_to(&v, "a", 2, 0, 4);
        assert_eq!((at(&v, "a"), at(&v, "b")), ((2, 0), (0, 0)));
        let more = [t("a", Size::Medium), t("b", Size::Medium), t("c", Size::Wide)];
        let w = arrange(&more, &v, 4);
        sound(&w, 4);
        assert_eq!((at(&w, "a"), at(&w, "b"), at(&w, "c")), ((2, 0), (0, 0), (0, 2)));
    }

    #[test]
    fn a_missing_app_leaves_no_empty_rows_and_a_wrong_place_is_not_used() {
        let l = [t("a", Size::Wide), t("gone", Size::Wide), t("b", Size::Wide)];
        let all = arrange(&l, &[], 4);
        let v = arrange(&[l[0].clone(), l[2].clone()], &all, 4);
        assert_eq!((at(&v, "a"), at(&v, "b")), ((0, 0), (0, 2)));
        // places of a wider grid, and two on the same spot
        let bad = [
            Placed { id: "a".into(), size: Size::Wide, x: 3, y: 0 },
            Placed { id: "b".into(), size: Size::Wide, x: 0, y: 0 },
            Placed { id: "gone".into(), size: Size::Wide, x: 0, y: 1 },
        ];
        let v = arrange(&l, &bad, 4);
        assert_eq!(v.len(), 3);
        sound(&v, 4);
    }

    #[test]
    fn a_moved_tile_swaps_or_pushes_down() {
        let l = [t("a", Size::Medium), t("b", Size::Medium), t("s1", Size::Small), t("s2", Size::Small), t("w", Size::Wide)];
        let v = arrange(&l, &[], 4);
        // over an equal one: they change places, nothing else moves
        let m = move_to(&v, "a", 2, 0, 4);
        sound(&m, 4);
        assert_eq!((at(&m, "a"), at(&m, "b"), at(&m, "s1")), ((2, 0), (0, 0), (0, 2)));
        // a small one into the middle of a big one: the big one goes down
        let m = move_to(&v, "s1", 1, 0, 4);
        sound(&m, 4);
        assert_eq!(at(&m, "s1"), (1, 0));
        assert_eq!(at(&m, "a"), (0, 1));
        // a big one over two small ones: they take its place, side by side
        let m = move_to(&v, "a", 0, 2, 4);
        sound(&m, 4);
        assert_eq!((at(&m, "a"), at(&m, "s1"), at(&m, "s2")), ((0, 2), (0, 0), (1, 0)));
        // dropped outside: inside
        let m = move_to(&v, "w", 9, -5, 4);
        assert_eq!(at(&m, "w"), (0, 0));
        sound(&m, 4);
        // the list keeps its order, an unknown tile changes nothing
        assert_eq!(m.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["a", "b", "s1", "s2", "w"]);
        assert_eq!(move_to(&v, "x", 0, 0, 4), v);
    }

    #[test]
    fn every_move_and_size_leaves_a_sound_layout() {
        let sizes = [Size::Small, Size::Medium, Size::Wide, Size::Large];
        let l: Vec<Tile> = (0..14).map(|i| t(&format!("t{i}"), sizes[(i * 7 + i / 3) % 4])).collect();
        for cols in [4, 6, 8, 12] {
            let v = arrange(&l, &[], cols);
            sound(&v, cols);
            for p in &v {
                for y in -1..=rows(&v) + 1 {
                    for x in -1..=cols {
                        let m = move_to(&v, &p.id, x, y, cols);
                        assert_eq!(m.len(), v.len());
                        sound(&m, cols);
                    }
                }
                for s in sizes {
                    let m = resize(&v, &p.id, s, cols);
                    assert_eq!(m.len(), v.len());
                    sound(&m, cols);
                }
            }
        }
    }

    #[test]
    fn a_resized_tile_stays_inside() {
        let l = [t("a", Size::Medium), t("b", Size::Medium), t("c", Size::Small)];
        let v = arrange(&l, &[], 4);
        let r = resize(&v, "b", Size::Wide, 4);
        sound(&r, 4);
        assert_eq!(at(&r, "b"), (0, 0));
        assert_eq!(Size::Medium.next(), Size::Wide);
        assert_eq!(Size::Large.next(), Size::Small);
    }

    #[test]
    fn saved_and_read_again() {
        let l = vec![t("web:https://a.example/x y", Size::Small), t("tile:photos", Size::Large)];
        assert_eq!(read_list(&write_list(&l)), l);
        let v = arrange(&l, &[], 4);
        assert_eq!(read_places(&write_places(&v)), v);
        // broken lines are left out, a double one counts once
        assert_eq!(read_list("9 a\nx\n\n1 b\n0 b\n1 "), [t("b", Size::Medium)]);
        assert!(read_places("1 0 b\n1 -1 0 b\n1 0 99999 b\n1 a 0 b").is_empty());
    }

    #[test]
    fn the_first_layout_has_the_home_apps_once() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let v = first(&s(&["phone", "messages", "browser", "camera"]), &s(&["settings", "weather", "calendar", "clock", "files", "camera"]));
        assert_eq!(v[0], t("phone", Size::Medium));
        let mut ids: Vec<&str> = v.iter().map(|t| t.id.as_str()).collect();
        assert!(!ids.contains(&"music") && ids.contains(&"settings"));
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
        sound(&arrange(&v, &[], 4), 4);
        let many: Vec<String> = (0..90).map(|i| format!("app{i}")).collect();
        assert_eq!(first(&[], &many).len(), 20);
        assert!(!first(&[], &[]).is_empty());
    }

    #[test]
    fn tiles_turn_one_after_the_other() {
        let can = [false, true, false, true];
        assert_eq!(next_turn(&can, -1), Some(1));
        assert_eq!(next_turn(&can, 1), Some(3));
        assert_eq!(next_turn(&can, 3), Some(1));
        assert_eq!(next_turn(&[false, true], 1), Some(1));
        assert_eq!(next_turn(&[false; 3], 0), None);
        assert_eq!(next_turn(&[], 5), None);
    }
}
