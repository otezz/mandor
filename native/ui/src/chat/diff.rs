//! Line diffs of an edit, with a little context around the change.

const CONTEXT: usize = 2;
/// Past this many cells the table costs more than it tells: all old lines, then all new ones.
const MAX_CELLS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Same,
    Add,
    Del,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub lines: Vec<(Op, String)>,
}

impl Diff {
    pub fn count(&self, op: Op) -> usize {
        self.lines.iter().filter(|(o, _)| *o == op).count()
    }

    fn push(&mut self, op: Op, lines: &[&str]) {
        self.lines
            .extend(lines.iter().map(|l| (op, (*l).to_owned())));
    }

    pub fn append(&mut self, other: Diff) {
        self.lines.extend(other.lines);
    }
}

fn lines(s: &str) -> Vec<&str> {
    s.strip_suffix('\n').unwrap_or(s).split('\n').collect()
}

/// A file written whole: every line is new.
pub fn written(content: &str) -> Diff {
    let mut d = Diff::default();
    d.push(Op::Add, &lines(content));
    d
}

pub fn diff(before: &str, after: &str) -> Diff {
    let (a, b) = (lines(before), lines(after));
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..]
        .iter()
        .rev()
        .zip(b[pre..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ca, cb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut d = Diff::default();
    d.push(Op::Same, &a[pre.saturating_sub(CONTEXT)..pre]);
    if before.is_empty() {
        d.push(Op::Add, cb);
    } else if after.is_empty() {
        d.push(Op::Del, ca);
    } else {
        changed(&mut d, ca, cb);
    }
    let tail = b.len() - suf;
    d.push(Op::Same, &b[tail..(tail + CONTEXT).min(b.len())]);
    d
}

fn changed(d: &mut Diff, a: &[&str], b: &[&str]) {
    let (n, m) = (a.len(), b.len());
    if n * m > MAX_CELLS {
        d.push(Op::Del, a);
        d.push(Op::Add, b);
        return;
    }
    // The longest common run of lines from (i, j) to the end.
    let w = m + 1;
    let mut common = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            common[i * w + j] = if a[i] == b[j] {
                common[(i + 1) * w + j + 1] + 1
            } else {
                common[(i + 1) * w + j].max(common[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            d.push(Op::Same, &a[i..=i]);
            (i, j) = (i + 1, j + 1);
        } else if i < n && (j == m || common[(i + 1) * w + j] >= common[i * w + j + 1]) {
            d.push(Op::Del, &a[i..=i]);
            i += 1;
        } else {
            d.push(Op::Add, &b[j..=j]);
            j += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(before: &str, after: &str) -> String {
        let mark = |op: &Op| match op {
            Op::Same => ' ',
            Op::Add => '+',
            Op::Del => '-',
        };
        let d = diff(before, after);
        let lines: Vec<_> = d
            .lines
            .iter()
            .map(|(o, l)| format!("{}{l}", mark(o)))
            .collect();
        lines.join("|")
    }

    #[test]
    fn a_change_keeps_two_lines_around_it() {
        assert_eq!(
            shown("a\nb\nc\nx\nd\ne\nf", "a\nb\nc\ny\nd\ne\nf"),
            " b| c|-x|+y| d| e"
        );
        assert_eq!(shown("a\nb\nc", "a\nn\nb\nc"), " a|+n| b| c");
    }

    #[test]
    fn common_lines_inside_a_change_stay() {
        assert_eq!(shown("1\nk\n2", "3\nk\n4"), "-1|+3| k|-2|+4");
    }

    #[test]
    fn new_and_emptied_text_have_no_ghost_line() {
        assert_eq!(shown("", "a\nb"), "+a|+b");
        assert_eq!(shown("a", ""), "-a");
        assert_eq!(written("a\nb\n").count(Op::Add), 2);
    }

    #[test]
    fn a_huge_change_is_not_compared_line_by_line() {
        let many = |p: &str| {
            (0..1500)
                .map(|i| format!("{p}{i}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let d = diff(&many("a"), &many("b"));
        assert_eq!((d.count(Op::Del), d.count(Op::Add)), (1500, 1500));
    }
}
