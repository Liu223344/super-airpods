//! Day-by-day heart history. Draw in local display time and never bridge missing readings.
use rune::{Color, El, Shape, canvas_with, col, el, icon, row};
use super::{Pal, State, label, surface, t, ui};
use crate::history::{self, Day, Reading};

const PAGE: usize = 6;
const GAP: u32 = 60;
const PAD: f32 = 6.;

#[derive(Default)]
pub struct Timeline {
    pub demo: bool,
    date: u32,
    cursor: Option<usize>,
    skip: usize,
}

fn date_text(d: u32) -> String { format!("{:04}-{:02}-{:02}", d/10000, d/100%100, d%100) }
fn clock(s: u32) -> String { format!("{:02}:{:02}:{:02}", s/3600, s/60%60, s%60) }
fn rose() -> Color { Color::srgb_u8(255, 55, 95) }
fn space() -> El { el().grow(1.) }

fn arrow(key: &str, previous: bool, enabled: bool, act: impl Fn(&mut State) + 'static) -> El {
    let name = t(if previous { "history.previous" } else { "history.next" });
    let b = row().key(key.to_owned()).size(32.,32.).center().radius(16.).fill(ui::fill())
        .role("button").label(name).child(label(if previous { "‹" } else { "›" },23.,500.,rose()));
    if enabled { b.hover_fill(rose().alpha(0.17)).on_press(act) } else { b.disabled(true).opacity(0.35) }
}

fn navigate(key: &str, previous: bool, date: Option<u32>) -> El {
    arrow(key, previous, date.is_some(), move |s| {
        s.timeline.date = date.unwrap_or_default();
        s.timeline.cursor = None;
        s.timeline.skip = 0;
    })
}

fn nearest(samples: &[Reading], second: u32) -> usize {
    let i = samples.partition_point(|r| r.second < second);
    if i == 0 { 0 }
    else if i == samples.len() || second - samples[i-1].second < samples[i].second - second { i-1 }
    else { i }
}

fn choose(s: &mut State, x: f32, w: f32, data: &[Reading]) {
    let f = ((x-PAD)/(w-2.*PAD).max(1.)).clamp(0.,1.);
    let second = data[0].second + (f*(data.last().unwrap().second-data[0].second) as f32).round() as u32;
    s.timeline.cursor = Some(nearest(data, second));
}

/// Keep the extrema in each horizontal bucket, in time order. The list retains all samples.
fn series(data: &[Reading]) -> Vec<Vec<Reading>> {
    let start = data[0].second;
    let span = (data.last().unwrap().second-start).max(1);
    let mut lines = Vec::new();
    let mut line = Vec::new();
    let mut i = 0;
    while i < data.len() {
        if i > 0 && data[i].second-data[i-1].second > GAP {
            lines.push(std::mem::take(&mut line));
        }
        let bucket = |j: usize| (data[j].second - start) * 320 / span;
        let (mut low, mut high, mut j) = (i, i, i+1);
        while j < data.len() && bucket(j) == bucket(i) && data[j].second-data[j-1].second <= GAP {
            if data[j].bpm < data[low].bpm { low = j; }
            if data[j].bpm > data[high].bpm { high = j; }
            j+=1;
        }
        let mut prev = None;
        for k in [i, low.min(high), low.max(high), j-1] {
            if prev != Some(k) { line.push(data[k]); prev = Some(k); }
        }
        i = j;
    }
    lines.push(line);
    lines
}

fn chart(day: &Day, point: Reading, low: u8, high: u8, p: &Pal) -> El {
    let data = day.samples.clone();
    let a = data[0].second;
    let b = data.last().unwrap().second;
    let floor = (low as i32-5)/10*10;
    let ceiling = ((high as i32+14)/10*10).max(floor+20);
    let lines = series(&data);
    let ink = ui::ink();
    let panel = p.cell;
    let plot = canvas_with(move |[w, h], _| {
        let mut shape = Shape::new();
        let xy = |r: Reading| {
            let t = if a==b { 0.5 } else { (r.second-a) as f32/(b-a) as f32 };
            let y = (ceiling-r.bpm as i32) as f32/(ceiling-floor) as f32;
            [PAD+t*(w-2.*PAD), PAD+y*(h-2.*PAD)]
        };
        let dot = |s: Shape, [x,y]: [f32;2], size, color| s.stroke([[x-0.01,y],[x+0.01,y]],size,color);
        for i in 0..=4 {
            let y = PAD + (h-2.*PAD)*i as f32/4.;
            shape = shape.stroke([[PAD,y],[w-PAD,y]],0.8,ink.alpha(0.10));
        }
        for line in &lines {
            let pts: Vec<_> = line.iter().copied().map(xy).collect();
            if pts.len()==1 { shape=dot(shape,pts[0],5.,rose()); }
            else { shape=shape.stroke(pts,2.2,rose()); }
        }
        let at = xy(point);
        shape=shape.stroke([[at[0],PAD],[at[0],h-PAD]],1.,rose().alpha(0.5));
        dot(dot(shape,at,11.,rose()),at,5.5,panel)
    }).key("history-plot").h(170.).grow(1.).min_w(0.).hit()
        .on_pointer_move_local({
            let data=data.clone();
            move |s: &mut State, event, _| choose(s,event.x,event.w,&data)
        })
        .on_drag(move |s: &mut State, d, _| choose(s,d.x,d.w,&data));
    let axis = col().w(30.).h(170.)
        .child(label(&ceiling.to_string(),11.,500.,p.label2)).child(space())
        .child(label(&((ceiling+floor)/2).to_string(),11.,500.,p.label2)).child(space())
        .child(label(&floor.to_string(),11.,500.,p.label2));
    let mut times = row().w_full().pr(34.).child(label(&clock(a),11.,480.,p.label2));
    if b > a { times=times.child(space()).child(label(&clock(b),11.,480.,p.label2)); }
    col().w_full().gap(3.).child(row().w_full().gap(4.).child(plot).child(axis)).child(times)
}

pub fn history_page(tl: &Timeline, p: &Pal) -> Vec<El> {
    let day = if tl.demo {
        Day { date: 20261228, samples: std::sync::Arc::new([68,70,69,74,72,78,83,81,87,85,78,72,74,73,75,70,72].into_iter()
            .enumerate().map(|(i,bpm)| Reading{second:33315+i as u32*15,bpm}).collect()), ..Day::default() }
    } else {
        let Some(day) = history::day(tl.date) else { return vec![label("…",16.,500.,p.label2)] };
        day
    };
    let data = &day.samples;
    let nav = row().w_full().center_y()
        .child(navigate("earlier", true, day.previous)).child(space())
        .child(label(&date_text(day.date),17.,640.,ui::ink())).child(space())
        .child(navigate("later", false, day.next));
    let mut out = vec![nav];
    if day.failed { out.push(label(&t("history.failed"),13.,500.,rose()).wrap()); }
    if data.is_empty() {
        out.push(surface(col().w_full().py(38.).px(20.).items_center().gap(12.),18.,p)
            .child(icon(&ui::HEART,36.).color(rose()))
            .child(label(&t("history.empty"),18.,660.,ui::ink()))
            .child(label(&t("history.start"),14.,470.,p.label2).wrap()));
    } else {
        let n = data.len();
        let sel = tl.cursor.filter(|i| *i<n).unwrap_or(n-1);
        let point = data[sel];
        let low=data.iter().map(|r|r.bpm).min().unwrap();
        let high=data.iter().map(|r|r.bpm).max().unwrap();
        let avg=(data.iter().map(|r|u64::from(r.bpm)).sum::<u64>() as f64/n as f64).round() as u8;
        let heading = row().w_full().center_y().gap(7.)
            .child(icon(&ui::HEART,18.).color(rose()))
            .child(label(&t(if tl.cursor.is_none() {"history.latest"} else {"history.selected"}),14.,620.,rose()))
            .child(space()).child(label(&format!("{}  {}",date_text(day.date),clock(point.second)),12.,500.,p.label2));
        let value = row().w_full().center_y().gap(7.)
            .child(label(&point.bpm.to_string(),36.,720.,ui::ink()))
            .child(label(&t("hr.unit"),13.,560.,p.label2))
            .child(space())
            .children(tl.cursor.map(|_| row().key("latest").px(10.).py(6.).radius(14.).fill(rose().alpha(0.12))
                .role("button").label(t("history.latest")).on_press(|s:&mut State| {s.timeline.cursor=None; s.timeline.skip=0;})
                .child(label(&t("history.latest"),12.,600.,rose()))));
        let mut stats=row().w_full();
        for (key,num) in [("history.min",low),("history.avg",avg),("history.max",high)] {
            stats=stats.child(col().grow(1.).flex_basis(0.).items_center().gap(3.)
                .child(label(&t(key),12.,480.,p.label2))
                .child(label(&num.to_string(),19.,660.,ui::ink())));
        }
        out.push(surface(col().w_full().padding(16.).gap(12.),18.,p)
            .child(heading).child(value).child(chart(&day,point,low,high,p))
            .child(el().w_full().h(0.5).fill(p.sep)).child(stats));
        let skip=tl.skip.min(n-1);
        let mut list=surface(col().w_full().px(16.).py(10.),16.,p);
        let header=row().w_full().center_y().gap(8.)
            .child(label(&t("history.all"),15.,650.,ui::ink())).child(label(&n.to_string(),13.,530.,p.label2))
            .child(space())
            .child(arrow("prev-set",true,skip>0,move|s|s.timeline.skip=skip.saturating_sub(PAGE)))
            .child(arrow("next-set",false,skip+PAGE<n,move|s|s.timeline.skip=skip+PAGE));
        list=list.child(header);
        for i in (0..n).rev().skip(skip).take(PAGE) {
            let r=data[i];
            let tint=if i==sel {rose()} else {ui::ink()};
            list=list.child(row().key(format!("reading-{i}")).w_full().h(39.).center_y().gap(7.)
                .role("button").label(format!("{} {}",clock(r.second),r.bpm))
                .on_press(move |s:&mut State|s.timeline.cursor=Some(i))
                .child(label(&clock(r.second),14.,500.,tint)).child(space())
                .child(label(&r.bpm.to_string(),15.,620.,tint)).child(label(&t("hr.unit"),12.,500.,p.label2)));
        }
        out.push(list);
    }
    out.push(label(&t("history.privacy"),12.,460.,p.label2).wrap().px(8.));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_preserves_first_point_gaps_and_extrema() {
        let mut d: Vec<_>=(0..5000).map(|second|Reading {second,bpm:80}).collect();
        assert_eq!(series(&d[..1]),vec![vec![d[0]]]);
        d[23].bpm=152;
        d[24].bpm=57;
        d.push(Reading {second:6500,bpm:72});
        let lines=series(&d);
        assert_eq!(lines.len(),2);
        assert!(lines[0].contains(&d[23]) && lines[0].contains(&d[24]));
        assert_eq!(nearest(&d,6490),5000);
        assert_eq!(clock(86399),"23:59:59");
    }
}
