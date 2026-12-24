use crate::viz::Edge;
use crate::viz_draw::{Align, Drawing, Ink, LINE, Spot, spread, title, widest, wrap};

const GAP: f32 = 18.;
const PORT: f32 = 14.;
const TRACK: f32 = 12.;
const PAD: f32 = 10.;
const LIMIT: f32 = 640.;
const MOST_STOPS: usize = 160;
const MOST_CROSSINGS: usize = 12;

struct Link {
    chain: Vec<usize>,
    label: Vec<String>,
    back: bool,
}

struct Hop {
    link: usize,
    from: usize,
    to: usize,
}

struct Lane {
    link: usize,
    from: usize,
    start: f32,
    end: f32,
    last: bool,
    track: Option<usize>,
}

pub fn graph(nodes: &[(String, String)], edges: &[Edge], room: f32) -> Drawing {
    let mut best: Option<Drawing> = None;
    for (across, limit) in [(true, 20), (false, 20), (false, 12)] {
        let Some(drawing) = place(nodes, edges, across, limit) else { return list(nodes, edges, room) };
        if drawing.width <= if across { room.min(LIMIT) } else { room } {
            return drawing;
        }
        if best.as_ref().is_none_or(|best| drawing.width < best.width) {
            best = Some(drawing);
        }
    }
    best.filter(|best| best.width <= room * 1.6).unwrap_or_else(|| list(nodes, edges, room))
}

fn list(nodes: &[(String, String)], edges: &[Edge], room: f32) -> Drawing {
    let mut drawing = Drawing::default();
    let limit = ((room / crate::viz_draw::ADVANCE - 6.) / 3.).clamp(8., 28.) as usize;
    let name = |id: &str| {
        let label = nodes.iter().find(|(key, _)| key == id).map_or("", |(_, label)| label);
        wrap(title(id, label), limit)
    };
    let rows: Vec<_> =
        edges.iter().map(|edge| (name(&edge.from), name(&edge.to), wrap(&edge.label, limit.max(16)))).collect();
    let to = widest(rows.iter().flat_map(|row| &row.0)) + 36.;
    let label = to + widest(rows.iter().flat_map(|row| &row.1)) + 16.;
    let mut y = 0.;
    for (from, target, text) in &rows {
        drawing.lines(0., y, Align::Left, from, Ink::Text);
        drawing.path(vec![(to - 28., y + LINE / 2.), (to - 8., y + LINE / 2.)], 1., Ink::Accent);
        drawing.head((to - 28., y + LINE / 2.), (to - 8., y + LINE / 2.), Ink::Accent);
        drawing.lines(to, y, Align::Left, target, Ink::Text);
        drawing.lines(label, y, Align::Left, text, Ink::Muted);
        y += from.len().max(target.len()).max(text.len()) as f32 * LINE;
    }
    for (id, _) in nodes.iter().filter(|(id, _)| !edges.iter().any(|edge| &edge.from == id || &edge.to == id)) {
        let name = name(id);
        drawing.lines(0., y, Align::Left, &name, Ink::Text);
        y += name.len() as f32 * LINE;
    }
    drawing
}

fn walk(at: usize, pairs: &[(usize, usize)], state: &mut [u8], back: &mut [bool]) {
    state[at] = 1;
    for (index, &(from, to)) in pairs.iter().enumerate() {
        if from != at || to == at {
            continue;
        }
        match state[to] {
            1 => back[index] = true,
            0 => walk(to, pairs, state, back),
            _ => {}
        }
    }
    state[at] = 2;
}

fn ranks(count: usize, pairs: &[(usize, usize)]) -> Vec<usize> {
    let mut rank = vec![0; count];
    for _ in 0..count {
        for &(from, to) in pairs {
            rank[to] = rank[to].max(rank[from] + 1);
        }
    }
    for node in (0..count).filter(|node| !pairs.iter().any(|pair| pair.1 == *node)) {
        if let Some(next) = pairs.iter().filter(|pair| pair.0 == node).map(|pair| rank[pair.1]).min() {
            rank[node] = next - 1;
        }
    }
    rank
}

fn crossings(layers: &[Vec<usize>], hops: &[Hop]) -> usize {
    let mut at = vec![(0, 0); layers.iter().map(Vec::len).sum()];
    for (row, layer) in layers.iter().enumerate() {
        for (index, &stop) in layer.iter().enumerate() {
            at[stop] = (row, index);
        }
    }
    let crosses = |a: &Hop, b: &Hop| {
        at[a.from].0 == at[b.from].0
            && (at[a.from].1 as i32 - at[b.from].1 as i32) * (at[a.to].1 as i32 - at[b.to].1 as i32) < 0
    };
    hops.iter().enumerate().map(|(index, a)| hops[index + 1..].iter().filter(|b| crosses(a, b)).count()).sum()
}

fn arrange(layers: &mut Vec<Vec<usize>>, hops: &[Hop], stops: usize) -> usize {
    let mut best = (crossings(layers, hops), layers.clone());
    for sweep in 0..12 {
        let down = sweep % 2 == 0;
        for step in 1..layers.len() {
            let row = if down { step } else { layers.len() - 1 - step };
            let beside = if down { row - 1 } else { row + 1 };
            let mut at = vec![None; stops];
            for (index, &stop) in layers[beside].iter().enumerate() {
                at[stop] = Some(index as f32);
            }
            let mut order: Vec<(f32, usize)> = layers[row]
                .iter()
                .enumerate()
                .map(|(index, &stop)| {
                    let near: Vec<f32> = hops
                        .iter()
                        .filter_map(|hop| match down {
                            true if hop.to == stop => at[hop.from],
                            false if hop.from == stop => at[hop.to],
                            _ => None,
                        })
                        .collect();
                    let mean = near.iter().sum::<f32>() / near.len().max(1) as f32;
                    (if near.is_empty() { index as f32 } else { mean }, stop)
                })
                .collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0));
            layers[row] = order.into_iter().map(|(_, stop)| stop).collect();
        }
        let count = crossings(layers, hops);
        if count < best.0 {
            best = (count, layers.clone());
        }
    }
    *layers = best.1;
    best.0
}

fn place(nodes: &[(String, String)], edges: &[Edge], across: bool, limit: usize) -> Option<Drawing> {
    let count = nodes.len();
    let mut drawing = Drawing::default();
    if count == 0 {
        return None;
    }
    let index = |id: &str| nodes.iter().position(|(key, _)| key == id).unwrap_or(0);
    let names: Vec<_> = nodes.iter().map(|(id, label)| wrap(title(id, label), limit + 4)).collect();
    let all: Vec<_> = edges.iter().map(|edge| (index(&edge.from), index(&edge.to))).collect();
    let (mut state, mut back) = (vec![0; count], vec![false; all.len()]);
    for node in 0..count {
        if state[node] == 0 {
            walk(node, &all, &mut state, &mut back);
        }
    }
    let ahead = |index: usize| if back[index] { (all[index].1, all[index].0) } else { all[index] };
    let straight: Vec<_> = (0..all.len()).filter(|&i| all[i].0 != all[i].1).map(ahead).collect();
    let rank = ranks(count, &straight);
    let depth = rank.iter().max()? + 1;
    let mut layers = vec![Vec::new(); depth];
    for node in 0..count {
        layers[rank[node]].push(node);
    }
    let mut stops = count;
    let mut links = Vec::new();
    let mut hops = Vec::new();
    let mut loops = vec![Vec::new(); count];
    for (index, edge) in edges.iter().enumerate() {
        let label = wrap(&edge.label, limit);
        let (from, to) = ahead(index);
        if from == to {
            loops[from].push(label);
            continue;
        }
        let mut chain = vec![from];
        for layer in &mut layers[rank[from] + 1..rank[to]] {
            layer.push(stops);
            chain.push(stops);
            stops += 1;
        }
        chain.push(to);
        hops.extend(chain.windows(2).map(|pair| Hop { link: links.len(), from: pair[0], to: pair[1] }));
        links.push(Link { chain, label, back: back[index] });
    }
    if links.len() > count * 2 + 2 || stops > MOST_STOPS || arrange(&mut layers, &hops, stops) > MOST_CROSSINGS {
        return None;
    }

    let extent = |link: usize| {
        let label = &links[link].label;
        if label.is_empty() {
            PORT
        } else if across {
            label.len() as f32 * LINE + 2.
        } else {
            widest(label) + 22.
        }
    };
    let enter: Vec<Vec<usize>> =
        (0..count).map(|node| (0..links.len()).filter(|&i| links[i].chain.last() == Some(&node)).collect()).collect();
    let leave: Vec<Vec<usize>> =
        (0..count).map(|node| (0..links.len()).filter(|&i| links[i].chain[0] == node).collect()).collect();
    let size: Vec<(f32, f32)> = names.iter().map(|name| (widest(name) + 20., name.len() as f32 * LINE + 8.)).collect();
    let mut half: Vec<f32> = (0..count)
        .map(|node| {
            let own = if across { size[node].1 } else { size[node].0 };
            let extents: Vec<f32> = enter[node].iter().map(|&link| extent(link)).collect();
            let least = extents.iter().copied().fold(f32::MAX, f32::min);
            let entering = if extents.is_empty() { 0. } else { extents.iter().sum::<f32>() - least + 16. };
            let leaving = leave[node].len().saturating_sub(1) as f32 * PORT + 16.;
            own.max(entering).max(leaving) / 2.
        })
        .collect();
    for node in 0..count {
        let Some(&target) = leave[node].first().and_then(|&link| links[link].chain.last()) else { continue };
        if leave[node].len() > 1 && leave[node] == enter[target] {
            half[node] = half[node].max(half[target]);
            half[target] = half[node];
        }
    }
    let mut before = vec![6.; stops];
    let mut after = vec![6.; stops];
    for node in 0..count {
        let over = enter[node].iter().filter(|&&link| !links[link].label.is_empty()).map(|&link| extent(link));
        let over = over.fold(0., f32::max);
        let inner = enter[node].iter().map(|&link| extent(link)).sum::<f32>()
            - enter[node].iter().map(|&link| extent(link)).fold(f32::MAX, f32::min).min(1e6);
        let reach = over + inner.max(0.) / 2.;
        before[node] = if across { half[node].max(reach) } else { half[node] };
        after[node] = if across { half[node] } else { half[node].max(reach) };
        if !loops[node].is_empty() {
            let text = loops[node].concat();
            let more = if across { 12. + text.len() as f32 * LINE } else { 24. + widest(&text) };
            after[node] = after[node].max(half[node] + more);
        }
    }

    let mut center = vec![0.; stops];
    let steps =
        |layer: &[usize]| -> Vec<f32> { layer.windows(2).map(|pair| after[pair[0]] + GAP + before[pair[1]]).collect() };
    for layer in &layers {
        let steps = steps(layer);
        let mut at = -steps.iter().sum::<f32>() / 2.;
        for (index, &stop) in layer.iter().enumerate() {
            at += if index == 0 { 0. } else { steps[index - 1] };
            center[stop] = at;
        }
    }
    for sweep in 0..16 {
        let down = sweep % 2 == 0;
        for step in 1..depth {
            let row = if down { step } else { depth - 1 - step };
            let want: Vec<f32> = layers[row]
                .iter()
                .map(|&stop| {
                    let near: Vec<f32> = hops
                        .iter()
                        .filter_map(|hop| match down {
                            true if hop.to == stop => Some(center[hop.from]),
                            false if hop.from == stop => Some(center[hop.to]),
                            _ => None,
                        })
                        .collect();
                    if near.is_empty() { center[stop] } else { near.iter().sum::<f32>() / near.len() as f32 }
                })
                .collect();
            for (at, &stop) in
                spread(&want, &steps(&layers[row]), f32::MIN / 4., f32::MAX / 4.).iter().zip(&layers[row])
            {
                center[stop] = *at;
            }
        }
    }

    let mut arrive = vec![0.; links.len()];
    let mut depart = vec![0.; links.len()];
    for node in 0..count {
        let mut order = enter[node].clone();
        order.sort_by(|&a, &b| {
            let previous = |link: usize| center[links[link].chain[links[link].chain.len() - 2]];
            previous(a).total_cmp(&previous(b))
        });
        let gaps: Vec<f32> = order.windows(2).map(|pair| extent(pair[usize::from(across)])).collect();
        let mut at = center[node] - gaps.iter().sum::<f32>() / 2.;
        for (index, &link) in order.iter().enumerate() {
            at += if index == 0 { 0. } else { gaps[index - 1] };
            arrive[link] = at;
        }
    }
    for (link, at) in links.iter().zip(&arrive) {
        let mut next = *at;
        for &stop in link.chain[1..link.chain.len() - 1].iter().rev() {
            if (center[stop] - next).abs() < PORT {
                center[stop] = next;
            }
            next = center[stop];
        }
    }
    for node in 0..count {
        let first = |link: usize| {
            let chain = &links[link].chain;
            if chain.len() == 2 { arrive[link] } else { center[chain[1]] }
        };
        let mut order = leave[node].clone();
        order.sort_by(|&a, &b| first(a).total_cmp(&first(b)));
        let (low, high) = (center[node] - half[node] + 8., center[node] + half[node] - 8.);
        let want: Vec<f32> = order.iter().map(|&link| first(link).clamp(low, high)).collect();
        for (at, link) in spread(&want, &vec![PORT; want.len()], low, high).into_iter().zip(order) {
            depart[link] = at;
        }
    }

    let length = |node: usize| if across { size[node].0 } else { size[node].1 };
    let spot = |along: f32, side: f32| -> Spot { if across { (along, side) } else { (side, along) } };
    let mut along = 0.;
    let mut words = Vec::new();
    for (row, layer) in layers.iter().enumerate() {
        let own = layer.iter().filter(|&&stop| stop < count);
        let tall = own.map(|&node| {
            let text = loops[node].concat();
            let more = if across { widest(&text) + PAD } else { text.len() as f32 * LINE };
            length(node).max(if text.is_empty() { 0. } else { more })
        });
        let edge = along + tall.fold(0., f32::max);
        let mut lanes: Vec<Lane> = hops
            .iter()
            .filter(|hop| layer.contains(&hop.from))
            .map(|hop| Lane {
                link: hop.link,
                from: hop.from,
                start: if hop.from < count { depart[hop.link] } else { center[hop.from] },
                end: if hop.to < count { arrive[hop.link] } else { center[hop.to] },
                last: hop.to < count,
                track: None,
            })
            .collect();
        let tracks = tracks(&mut lanes);
        let label = |lane: &Lane| {
            let label = &links[lane.link].label;
            if !lane.last || label.is_empty() {
                0.
            } else if across {
                widest(label) + 14.
            } else {
                label.len() as f32 * LINE + 2.
            }
        };
        let turn = if tracks == 0 { 0. } else { TRACK * (tracks - 1) as f32 };
        let next = edge + (TRACK + turn + lanes.iter().map(label).fold(0., f32::max) + 12.).max(36.);
        for lane in &lanes {
            let link = &links[lane.link];
            let start = along + if lane.from < count { length(lane.from) } else { 0. };
            let track = edge + TRACK + lane.track.unwrap_or(0) as f32 * TRACK;
            let mut points = vec![spot(start, lane.start)];
            if lane.track.is_some() {
                points.extend([spot(track, lane.start), spot(track, lane.end)]);
            }
            points.push(spot(next, lane.end));
            if lane.last && !link.back {
                drawing.head(points[points.len() - 2], points[points.len() - 1], Ink::Accent);
            }
            if lane.from < count && link.back {
                drawing.head(points[1], points[0], Ink::Accent);
            }
            drawing.path(points, 1., Ink::Accent);
            if lane.last {
                let tall = link.label.len() as f32 * LINE;
                let clear = if tracks == 0 { start } else { edge + TRACK + turn };
                words.push(if across {
                    (((clear + next - 7.) / 2., lane.end - tall - 1.), Align::Center, link.label.clone())
                } else {
                    ((lane.end + 8., (clear + next - 7. - tall) / 2.), Align::Left, link.label.clone())
                });
            }
        }
        for &node in layer.iter().filter(|&&stop| stop < count) {
            let (x, y) = spot(along, center[node] - half[node]);
            let (w, h) = if across { (size[node].0, half[node] * 2.) } else { (half[node] * 2., size[node].1) };
            drawing.boxed(x, y, w, h, &names[node]);
            if loops[node].is_empty() {
                continue;
            }
            let text = loops[node].concat();
            let points = if across {
                words.push(((x + 8., y + h + 12.), Align::Left, text));
                vec![(x + 8., y + h), (x + 8., y + h + 11.), (x + 26., y + h + 11.), (x + 26., y + h)]
            } else {
                words.push(((x + w + 24., y + (h - text.len() as f32 * LINE) / 2.), Align::Left, text));
                let middle = y + h / 2.;
                vec![(x + w, middle - 7.), (x + w + 18., middle - 7.), (x + w + 18., middle + 7.), (x + w, middle + 7.)]
            };
            drawing.head(points[2], points[3], Ink::Accent);
            drawing.path(points, 1., Ink::Accent);
        }
        if row + 1 < depth {
            along = next;
        }
    }
    for ((x, y), align, label) in words {
        drawing.lines(x, y, align, &label, Ink::Text);
    }
    Some(drawing.trim())
}

fn tracks(lanes: &mut [Lane]) -> usize {
    let mut order: Vec<usize> = (0..lanes.len()).filter(|&i| (lanes[i].start - lanes[i].end).abs() > 0.5).collect();
    order.sort_by(|&a, &b| {
        let key = |lane: &Lane| {
            let back = lane.start > lane.end;
            (back, if back { lane.start } else { -lane.start })
        };
        let (a, b) = (key(&lanes[a]), key(&lanes[b]));
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    let mut used: Vec<Vec<(f32, f32)>> = Vec::new();
    for index in order {
        let lane = &mut lanes[index];
        let (low, high) = (lane.start.min(lane.end) - 6., lane.start.max(lane.end) + 6.);
        let free = used.iter().rposition(|track| track.iter().any(|&(from, to)| low < to && from < high));
        let track = free.map_or(0, |busy| busy + 1);
        if track == used.len() {
            used.push(Vec::new());
        }
        used[track].push((low + 6., high - 6.));
        lane.track = Some(track);
    }
    used.len()
}

#[cfg(test)]
mod tests {
    use crate::viz_draw::tests::{clashes, draw};

    #[test]
    fn labels_stay_clear_of_lines_and_boxes() {
        for body in [
            "graph\ns: Sensor\nt: Timer\np: Pump\ns -> t: dry\nt -> p: start",
            "graph\nweb: Web app\napi: API\nq: Job queue\nw: Worker\ndb: Database\nweb -> api: request\napi -> web: response\napi -> q: enqueue\nq -> w: next job\nw -> db: save result\napi -> db: read",
            "graph\na -> b: in stock\na -> c: sold out\nb -> d\nc -> d: later\nd -> a: again\nb -> b: retry",
            "graph\na -> b: one\na -> b: two\na -> b: three\nb -> a: four",
            "graph\na: Alone\nb: Also alone",
        ] {
            for room in [300., 560., 900., f32::MAX] {
                let found = clashes(&draw(body, room));
                assert!(found.is_empty(), "{found:?} in {body} at {room}");
            }
        }
    }

    #[test]
    fn a_chain_is_a_straight_line_and_a_dense_graph_a_list() {
        let chain = draw("graph\na: Sensor\nb: Timer\na -> b: dry", 600.);
        assert!(chain.width > chain.height * 2.);
        let mut dense = String::from("graph");
        for a in 0..8 {
            for b in 0..7 {
                dense.push_str(&format!("\nn{a} -> n{}: x", (a + b + 1) % 8));
            }
        }
        assert_eq!(draw(&dense, 600.).labels.len(), 56 * 3);
    }

    #[test]
    fn random_graphs_mostly_read_clearly() {
        let mut seed = 7u32;
        let mut next = |limit: u32| {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            (seed >> 16) % limit
        };
        let mut bad = Vec::new();
        for _ in 0..300 {
            let nodes = 3 + next(8);
            let mut body = String::from("graph");
            for _ in 0..nodes + next(4) {
                body.push_str(&format!("\nn{} -> n{}: label {}", next(nodes), next(nodes), next(90)));
            }
            let drawing = draw(&body, 700.);
            assert!(drawing.width.is_finite() && drawing.height < 4000.);
            let found = clashes(&drawing);
            if !found.is_empty() {
                bad.push((body, found));
            }
        }
        assert!(bad.is_empty(), "{} of 300: {:#?}", bad.len(), bad.first());
    }
}
