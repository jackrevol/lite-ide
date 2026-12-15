use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub lanes: usize,
}
pub struct Node {
    pub lane: usize,
    pub parents: Vec<usize>,
    pub labels: Vec<String>,
}
pub fn load(root: &Path, fetch: bool) -> Result<Graph> {
    if fetch {
        git(root, &["fetch", "--all", "--prune"])?;
    }
    let mut labels: HashMap<String, Vec<String>> = HashMap::new();
    let refs = git(
        root,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    for line in refs.lines() {
        let Some((hash, name)) = line.split_once(' ') else {
            continue;
        };
        let name = if let Some(local) = name.strip_prefix("refs/heads/") {
            format!("로컬  {local}")
        } else if let Some(remote) = name.strip_prefix("refs/remotes/") {
            format!("원격  {remote}")
        } else {
            continue;
        };
        labels.entry(hash.into()).or_default().push(name);
    }
    for tree in worktrees(root)? {
        if let Ok(hash) = git(&tree.root, &["rev-parse", "--verify", "HEAD"]) {
            labels.entry(hash.trim().into()).or_default().push(format!(
                "작업  {} · {}",
                tree.branch,
                tree.root.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
    }
    let data = git(root, &["rev-list", "--topo-order", "--parents", "--all"])?;
    Ok(compress(&data, labels))
}
fn compress(data: &str, mut labels: HashMap<String, Vec<String>>) -> Graph {
    let mut order = vec![];
    let mut parents = HashMap::new();
    let mut targets = HashSet::new();
    let mut keep = HashSet::new();
    for line in data.lines() {
        let mut iter = line.split_ascii_whitespace();
        let Some(id) = iter.next() else { continue };
        let ids: Vec<_> = iter.collect();
        if ids.len() != 1 || labels.contains_key(id) {
            keep.insert(id);
        }
        for &target in &ids {
            if !targets.insert(target) {
                keep.insert(target);
            }
        }
        order.push(id);
        parents.insert(id, ids);
    }
    let visible: Vec<_> = order
        .into_iter()
        .filter(|id| keep.contains(id) || !targets.contains(id))
        .collect();
    let index: HashMap<_, _> = visible.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let mut lanes: Vec<Option<&str>> = vec![];
    let mut graph = Graph::default();
    for id in visible {
        let lane = lanes
            .iter()
            .position(|s| *s == Some(id))
            .or_else(|| lanes.iter().position(Option::is_none))
            .unwrap_or(lanes.len());
        if lane == lanes.len() {
            lanes.push(None)
        }
        lanes[lane] = None;
        let mut links = vec![];
        for &parent in &parents[id] {
            let mut to = parent;
            while !index.contains_key(to) {
                let Some(next) = parents.get(to).and_then(|p| p.first()) else {
                    break;
                };
                to = next;
            }
            if let Some(&dest) = index.get(to) {
                links.push(dest);
                if !lanes.contains(&Some(to)) {
                    if lanes[lane].is_none() {
                        lanes[lane] = Some(to);
                    } else if let Some(slot) = lanes.iter_mut().find(|s| s.is_none()) {
                        *slot = Some(to);
                    } else {
                        lanes.push(Some(to));
                    }
                }
            }
        }
        graph.nodes.push(Node {
            lane,
            parents: links,
            labels: labels.remove(id).unwrap_or_default(),
        });
    }
    graph.lanes = lanes.len();
    graph
}
#[cfg(test)]
#[test]
fn compresses_linear_history_but_preserves_junctions() {
    let graph = compress(
        "a b c\nb d\nc e\ne d\nd f\nf g\ng\n",
        HashMap::from([("b".into(), vec!["main".into()])]),
    );
    assert_eq!(graph.nodes.len(), 4);
    assert_eq!(graph.nodes[0].parents, [1, 2]);
    assert_eq!(graph.nodes[1].parents, [2]);
    assert_eq!(graph.nodes[2].parents, [3]);
}
