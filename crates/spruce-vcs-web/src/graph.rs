//! Commit graph: main as the trunk, one coloured lane per task branch that forks off main,
//! carries its checkpoints and returns as a squash commit. Rendered as one SVG strip per row.

use super::html::{ago, diffstat, enc, esc};
use super::pages::{Commit, log};
use spruce_vcs_core::error::Result;
use spruce_vcs_core::meta::{self, Status};
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::util::short;

const COLORS: [&str; 8] = ["#3b82c4", "#d9622b", "#8b5cf6", "#0f9b8e", "#d14d8a", "#b7871d", "#5b8c2a", "#6c7fd8"];
const LANE: f32 = 18.0;
const X0: f32 = 14.0;
const MAIN_H: f32 = 52.0;
const CP_H: f32 = 30.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Main,
    Checkpoint,
    Sync,
    Tip,
}

struct Node {
    c: Option<Commit>,
    ts: i64,
    iso: String,
    kind: Kind,
    branch: Option<usize>,
}

struct Lane {
    name: String,
    status: Status,
    ready: bool,
    nodes: Vec<usize>,
    squash: Option<usize>,
    base: Option<usize>,
    lane: usize,
    top: usize,
    bottom: usize,
    color: &'static str,
}

pub struct Opts {
    pub main_limit: usize,
    pub per_branch: usize,
}

/// Stable colour per branch name.
pub fn color_for(name: &str) -> &'static str {
    let h = name.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    COLORS[h as usize % COLORS.len()]
}

fn x(lane: usize) -> f32 {
    X0 + lane as f32 * LANE
}

/// Order nodes newest-first while honouring "must be above" edges (Kahn, newest available first).
fn order(nodes: &[Node], edges: &[(usize, usize)]) -> Vec<usize> {
    let n = nodes.len();
    let mut indeg = vec![0usize; n];
    let mut out: Vec<Vec<usize>> = vec![vec![]; n];
    for &(a, b) in edges {
        out[a].push(b);
        indeg[b] += 1;
    }
    let mut avail: Vec<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    let mut res = Vec::with_capacity(n);
    while !avail.is_empty() {
        let (pos, _) = avail
            .iter()
            .enumerate()
            .max_by_key(|(_, i)| (nodes[**i].ts, nodes[**i].kind == Kind::Main, usize::MAX - **i))
            .expect("non-empty");
        let i = avail.swap_remove(pos);
        res.push(i);
        for &j in &out[i] {
            indeg[j] -= 1;
            if indeg[j] == 0 {
                avail.push(j);
            }
        }
    }
    res
}

pub fn render(repo: &Repo, o: Opts) -> Result<String> {
    let main_ref = repo.main_ref();
    let Some(main_head) = repo.main_head() else {
        return Ok("<div class=\"empty\">Nothing on main yet.</div>".into());
    };
    let mains = log(repo, &["--first-parent", "-n", &o.main_limit.to_string(), &main_ref])?;
    let oldest = mains.last().map(|c| c.ts).unwrap_or(0);
    let main_has_more = mains.last().is_some_and(|c| c.parents > 0);

    let mut nodes: Vec<Node> = vec![];
    let mut edges: Vec<(usize, usize)> = vec![];
    let mut by_sha = std::collections::HashMap::new();
    for (k, c) in mains.into_iter().enumerate() {
        by_sha.insert(c.sha.clone(), k);
        nodes.push(Node { ts: c.ts, iso: c.time.clone(), c: Some(c), kind: Kind::Main, branch: None });
        if k > 0 {
            edges.push((k - 1, k));
        }
    }

    let mut metas: Vec<_> = meta::list(&repo.git)?.into_iter().map(|(m, _)| m).collect();
    metas.sort_by(|a, b| b.created.cmp(&a.created));
    // a merged branch whose squash commit is not in the window started before it too: nothing of it is drawn
    metas.retain(|m| m.status != Status::Merged || m.merged_as.as_ref().is_some_and(|s| by_sha.contains_key(s)));
    // each branch needs a few git calls (head, merge base, its commits): run them side by side
    let per_branch = o.per_branch.to_string();
    let not_main = format!("^{main_ref}");
    // per branch: merge base with main, its own commits, whether it is ready
    type Gathered = Result<(Option<String>, Vec<Commit>, bool)>;
    let gathered: Vec<Gathered> = std::thread::scope(|scope| {
        let chunk = metas.len().div_ceil(8).max(1);
        let jobs: Vec<_> = metas
            .chunks(chunk)
            .map(|part| {
                let (main_head, per_branch, not_main) = (&main_head, &per_branch, &not_main);
                scope.spawn(move || {
                    part.iter()
                        .map(|m| {
                            let head = repo.remote_head(&m.name).unwrap_or_else(|| m.head.clone());
                            let base_sha = repo.git.run(&["merge-base", main_head, &head]).ok();
                            let commits = log(repo, &["--first-parent", "-n", per_branch, &head, not_main])?;
                            Ok((base_sha, commits, meta::is_ready(repo, m)))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        jobs.into_iter().flat_map(|j| j.join().expect("graph worker")).collect()
    });
    let mut lanes: Vec<Lane> = vec![];
    for (m, got) in metas.into_iter().zip(gathered) {
        let (base_sha, commits, ready) = got?;
        let squash = m.merged_as.as_ref().and_then(|s| by_sha.get(s).copied());
        let base = base_sha.as_ref().and_then(|b| by_sha.get(b).copied());
        let created_ts = chrono::DateTime::parse_from_rfc3339(&m.created).map(|t| t.timestamp()).unwrap_or(0);
        let newest = commits.first().map(|c| c.ts).unwrap_or(created_ts);
        if squash.is_none() && base.is_none() && newest < oldest {
            continue; // entirely outside the window
        }
        if m.status == Status::Merged && squash.is_none() && base.is_none() {
            continue;
        }
        let b = lanes.len();
        let mut own = vec![];
        if commits.is_empty() {
            if m.status != Status::Open {
                continue;
            }
            own.push(nodes.len());
            nodes.push(Node { c: None, ts: created_ts, iso: m.created.clone(), kind: Kind::Tip, branch: Some(b) });
        }
        for c in commits {
            let kind = if c.parents > 1 { Kind::Sync } else { Kind::Checkpoint };
            own.push(nodes.len());
            nodes.push(Node { ts: c.ts, iso: c.time.clone(), c: Some(c), kind, branch: Some(b) });
        }
        for w in own.windows(2) {
            edges.push((w[0], w[1]));
        }
        if let (Some(s), Some(first)) = (squash, own.first()) {
            edges.push((s, *first));
        }
        if let (Some(last), Some(bs)) = (own.last(), base) {
            edges.push((*last, bs));
        }
        lanes.push(Lane {
            ready,
            name: m.name,
            status: m.status,
            nodes: own,
            squash,
            base,
            lane: 0,
            top: 0,
            bottom: 0,
            color: COLORS[0],
        });
    }

    let ord = order(&nodes, &edges);
    let mut row_of = vec![0usize; nodes.len()];
    for (r, &i) in ord.iter().enumerate() {
        row_of[i] = r;
    }
    let rows = ord.len();

    // lanes: greedy interval packing, touching intervals may share a lane
    let mut taken: Vec<Vec<(usize, usize)>> = vec![];
    let mut idx: Vec<usize> = (0..lanes.len()).collect();
    for l in lanes.iter_mut() {
        l.top = l.squash.map(|s| row_of[s]).unwrap_or_else(|| l.nodes.iter().map(|&n| row_of[n]).min().unwrap_or(0));
        l.bottom = l.base.map(|b| row_of[b]).unwrap_or(rows.saturating_sub(1));
    }
    idx.sort_by_key(|&i| lanes[i].top);
    for i in idx {
        let (t, b) = (lanes[i].top, lanes[i].bottom);
        let slot = taken.iter().position(|iv| iv.iter().all(|&(t2, b2)| !(t < b2 && t2 < b))).unwrap_or_else(|| {
            taken.push(vec![]);
            taken.len() - 1
        });
        taken[slot].push((t, b));
        lanes[i].lane = slot + 1;
    }
    // colours: start from the branch's own colour, but never repeat one of a concurrent branch
    let mut by_top: Vec<usize> = (0..lanes.len()).collect();
    by_top.sort_by_key(|&i| lanes[i].top);
    let mut done: Vec<usize> = vec![];
    for i in by_top {
        let (t, b) = (lanes[i].top, lanes[i].bottom);
        let used: Vec<&str> =
            done.iter().filter(|&&j| t <= lanes[j].bottom && lanes[j].top <= b).map(|&j| lanes[j].color).collect();
        let start = COLORS.iter().position(|c| *c == color_for(&lanes[i].name)).unwrap_or(0);
        lanes[i].color = (0..COLORS.len())
            .map(|k| COLORS[(start + k) % COLORS.len()])
            .find(|c| !used.contains(c))
            .unwrap_or(COLORS[start]);
        done.push(i);
    }
    let width = x(taken.len()) + 12.0;

    // main trunk extent
    let main_rows: Vec<usize> =
        nodes.iter().enumerate().filter(|(_, n)| n.kind == Kind::Main).map(|(i, _)| row_of[i]).collect();
    let main_top = main_rows.iter().min().copied();
    let main_bottom = main_rows.iter().max().copied();

    let marked = super::marks::by_target(repo);
    let mut html = String::from("<div class=\"graph\">");
    for (r, &i) in ord.iter().enumerate() {
        let n = &nodes[i];
        let h = if n.kind == Kind::Main { MAIN_H } else { CP_H };
        let mid = h / 2.0;
        let mut svg = String::new();
        // trunk
        if let (Some(mt), Some(mb)) = (main_top, main_bottom)
            && r >= mt
            && r <= mb
        {
            let y1 = if r == mt { mid } else { 0.0 };
            let y2 = if r == mb && !main_has_more { mid } else { h };
            svg.push_str(&format!("<line x1=\"{X0}\" y1=\"{y1}\" x2=\"{X0}\" y2=\"{y2}\" class=\"trunk\"/>"));
        }
        // lanes
        for l in &lanes {
            let lx = x(l.lane);
            let c = l.color;
            let cls = if l.status == Status::Closed { "lane closed" } else { "lane" };
            if r > l.top && r < l.bottom {
                svg.push_str(&format!(
                    "<line x1=\"{lx}\" y1=\"0\" x2=\"{lx}\" y2=\"{h}\" stroke=\"{c}\" class=\"{cls}\"/>"
                ));
            }
            if r == l.top && l.top != l.bottom {
                if l.squash.is_some() {
                    svg.push_str(&format!(
                        "<path d=\"M{lx},{h} C{lx},{:.1} {:.1},{mid} {X0},{mid}\" stroke=\"{c}\" class=\"{cls}\"/>",
                        mid + 4.0,
                        X0 + 10.0
                    ));
                } else {
                    svg.push_str(&format!(
                        "<line x1=\"{lx}\" y1=\"{mid}\" x2=\"{lx}\" y2=\"{h}\" stroke=\"{c}\" class=\"{cls}\"/>"
                    ));
                }
            }
            if r == l.bottom && l.top != l.bottom {
                if l.base.is_some() {
                    svg.push_str(&format!(
                        "<path d=\"M{X0},{mid} C{:.1},{mid} {lx},{:.1} {lx},0\" stroke=\"{c}\" class=\"{cls}\"/>",
                        X0 + 10.0,
                        mid - 4.0
                    ));
                } else {
                    svg.push_str(&format!(
                        "<line x1=\"{lx}\" y1=\"0\" x2=\"{lx}\" y2=\"{h}\" stroke=\"{c}\" class=\"{cls}\"/>"
                    ));
                }
            }
        }
        // node
        let lane = n.branch.map(|b| &lanes[b]);
        match (n.kind, lane) {
            (Kind::Main, _) => {
                let merged = lanes.iter().find(|l| l.squash == Some(i));
                let ring = merged.map(|l| l.color).unwrap_or("var(--accent)");
                svg.push_str(&format!(
                    "<circle cx=\"{X0}\" cy=\"{mid}\" r=\"6.5\" fill=\"var(--surface)\" stroke=\"{ring}\" stroke-width=\"2.5\"/>\
                     <circle cx=\"{X0}\" cy=\"{mid}\" r=\"3\" fill=\"var(--accent)\"/>"
                ));
            }
            (Kind::Checkpoint, Some(l)) => {
                svg.push_str(&format!("<circle cx=\"{}\" cy=\"{mid}\" r=\"4\" fill=\"{}\"/>", x(l.lane), l.color));
            }
            (Kind::Sync, Some(l)) => {
                svg.push_str(&format!(
                    "<circle cx=\"{}\" cy=\"{mid}\" r=\"4\" fill=\"var(--surface)\" stroke=\"{}\" stroke-width=\"2\"/>",
                    x(l.lane),
                    l.color
                ));
            }
            (Kind::Tip, Some(l)) => {
                svg.push_str(&format!(
                    "<circle cx=\"{}\" cy=\"{mid}\" r=\"4.5\" fill=\"var(--surface)\" stroke=\"{}\" stroke-width=\"2\" stroke-dasharray=\"2 2\"/>",
                    x(l.lane),
                    l.color
                ));
            }
            _ => {}
        }
        if let Some(l) = lane
            && l.status == Status::Open
            && l.nodes.first() == Some(&i)
        {
            svg.push_str(&format!(
                    "<circle cx=\"{}\" cy=\"{mid}\" r=\"8\" fill=\"none\" stroke=\"{}\" stroke-opacity=\".35\" stroke-width=\"3\"/>",
                    x(l.lane),
                    l.color
                ));
        }
        let svg = format!(
            "<svg class=\"g\" width=\"{width}\" height=\"{h}\" viewBox=\"0 0 {width} {h}\" aria-hidden=\"true\">{svg}</svg>"
        );

        let chip = |l: &Lane| {
            let state = if l.ready { "ready" } else { l.status.as_str() };
            format!("<span class=\"chip\" style=\"--c:{}\">{}<em>{state}</em></span>", l.color, esc(&l.name))
        };
        let body = match (&n.c, n.kind) {
            (Some(c), Kind::Main) => {
                let merged = lanes.iter().find(|l| l.squash == Some(i));
                let tag = merged.map(chip).unwrap_or_else(|| {
                    if c.branch.is_empty() {
                        String::new()
                    } else {
                        format!("<span class=\"chip\">{}</span>", esc(&c.branch))
                    }
                });
                format!(
                    "<a class=\"g-row g-main\" href=\"/commit/{}\" style=\"height:{h}px\">{svg}\
                     <div class=\"g-body\"><div class=\"g-title\">{}</div><div class=\"g-sub\"><code>{}</code><span>{}</span><span>{}</span>{tag}{}</div></div>\
                     <div class=\"g-side\">{}</div></a>",
                    c.sha,
                    esc(if c.subject.is_empty() { "(no message)" } else { &c.subject }),
                    short(&c.sha),
                    esc(&c.author),
                    ago(&c.time),
                    super::marks::badges(&marked, &c.sha),
                    diffstat(&c.stat)
                )
            }
            (Some(c), kind) => {
                let l = lane.expect("branch node");
                let label = if kind == Kind::Sync { "pulled main" } else { "checkpoint" };
                let head_chip = if l.nodes.first() == Some(&i) && l.squash.is_none() {
                    format!("<a class=\"chip-link\" href=\"/branch/{}\">{}</a>", enc(&l.name), chip(l))
                } else {
                    String::new()
                };
                format!(
                    "<div class=\"g-row g-cp\" style=\"height:{h}px\">{svg}<div class=\"g-body\"><div class=\"g-sub\">\
                     <a href=\"/commit/{}\"><span class=\"g-cp-label\">{label}</span> <code>{}</code></a><span>{}</span>{}{head_chip}</div></div>\
                     <div class=\"g-side\"></div></div>",
                    c.sha,
                    short(&c.sha),
                    ago(&c.time),
                    diffstat(&c.stat)
                )
            }
            (None, _) => {
                let l = lane.expect("tip");
                format!(
                    "<div class=\"g-row g-cp\" style=\"height:{h}px\">{svg}<div class=\"g-body\"><div class=\"g-sub\">\
                     <span class=\"g-cp-label\">started, no checkpoints yet</span><span>{}</span>\
                     <a class=\"chip-link\" href=\"/branch/{}\">{}</a></div></div><div class=\"g-side\"></div></div>",
                    ago(&n.iso),
                    enc(&l.name),
                    chip(l)
                )
            }
        };
        html.push_str(&body);
    }
    html.push_str("</div>");
    Ok(html)
}
