use std::borrow::Cow;
use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;
use std::sync::Arc;

use rune::{
    DragImage, DragItem, El, GrowthSpec, Icon, Image, KeyboardDismissMode, Pixels, ScrollSpec,
    SelectedText, SurfaceFit, TextHighlight, Tx, col, el, row, text,
};
use rune_kit::{Case, CodeFrame, Highlight, Markdown};

use super::button::{icon_button, mini_button};
use super::icons::{BRAIN, CHAT, CHEVRON_RIGHT, COPY, WRAP, icon, small_icon};
use super::status::working_mark;
use crate::chat::diff::{Diff, Op};
use crate::find::ranges;
use crate::style::{COLUMN_W, Ui, radius, space};

/// Nothing gets taller than this in a tool's row; it scrolls instead.
const RESULT_H: f32 = 320.0;
/// Has the text it is given copied.
pub type Copier<S> = fn(&mut S, &str, &mut Tx);

/// Laying out more lines than anyone reads would only cost time.
const MOST_LINES: usize = 400;

/// The conversation: rows made as they come into view, kept at the bottom while new ones come.
pub fn transcript<S: 'static>(
    ui: &Ui,
    key: String,
    rows: usize,
    seen: impl Fn(&mut S, usize) + 'static,
    row_key: impl for<'a> Fn(&'a S, usize) -> Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    let list = col()
        .key("rows")
        .w_full()
        .pt(ui.pick(space::S4, space::S3))
        .pb(ui.pick(space::S6, space::S5) - space::S4)
        .growth(GrowthSpec::default())
        .virtual_rows(rows, 96.0, row_key, build)
        .visible_rows_inset(ROW_TOP + 1.0, 0.0)
        .on_visible_rows_detail(move |s: &mut S, rows| {
            seen(s, rows.overlapping.start);
            false
        });
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::stick_bottom())
        .scroll_edge_fade(ROW_TOP)
        .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
        .selection_group(true)
        .child(list)
}

/// How far below the top a row is clear of the fade there.
pub const ROW_TOP: f32 = space::S4;

/// Names the words that were found and are shown.
pub const FOUND: &str = "found";

/// Marks what is sought everywhere in `el`, which holds no Markdown. Also how often it is there.
pub fn mark_found(ui: &Ui, el: El, seek: Seek) -> (El, usize) {
    let mut found = 0;
    let el = el.highlight_texts(|words| {
        let mark = |at| {
            let mark = if seek.now == Some(found) {
                let mark = TextHighlight::new(at, ui.c.button);
                mark.color(ui.c.button_text).key(FOUND)
            } else {
                TextHighlight::new(at, ui.c.quiet.alpha(0.35))
            };
            found += 1;
            mark.radius(2.0)
        };
        ranges(words, seek.query)
            .into_iter()
            .map(mark)
            .collect::<Vec<_>>()
    });
    (el, found)
}

/// One row of the conversation, in its centred column.
pub fn transcript_row(ui: &Ui, content: El) -> El {
    let side = ui.pick(space::S5, space::S4);
    row().w_full().justify_center().child(
        col()
            .w_full()
            .max_w(COLUMN_W + 2.0 * side)
            .px(side)
            .pb(space::S4)
            .child(content),
    )
}

/// One long text in place of the conversation.
pub fn reading_page(ui: &Ui, key: String, content: El) -> El {
    let content = transcript_row(ui, content);
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(ROW_TOP)
        .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
        .selection_group(true)
        .child(content.pt(ui.pick(space::S4, space::S3)))
}

/// What the user said, with the pictures sent along. `waiting` for claude to take it in.
pub fn bubble(ui: &Ui, words: &str, pictures: Vec<El>, waiting: bool) -> El {
    let mut inside = col()
        .max_w_frac(ui.pick(0.8, 0.88))
        .px(14.0)
        .py(10.0)
        .gap(space::S2)
        .corners([radius::BOX, radius::BOX, space::S1, radius::BOX]);
    inside = if waiting {
        inside.border(1.0, ui.c.line).opacity(0.75)
    } else {
        inside.fill(ui.c.raised)
    };
    if !pictures.is_empty() {
        inside = inside.child(row().gap(space::S2).flex_wrap().children(pictures));
    }
    if !words.is_empty() {
        inside = inside.child(
            text(words)
                .font(ui.reading())
                .color(ui.c.text)
                .wrap_anywhere()
                .selectable(true),
        );
    }
    col().w_full().items_end().child(inside)
}

/// A line of actions under a bubble.
pub fn bubble_foot(ui: &Ui, why: &str) -> El {
    row()
        .w_full()
        .justify_end()
        .gap(space::S4)
        .pt(space::S2)
        .child(text(why).font(ui.small()).color(ui.c.quiet))
}

/// A small picture, or a mark where there is none to show.
pub fn thumbnail(ui: &Ui, pixels: Option<&Pixels>, placeholder: &'static Icon) -> El {
    let frame = row()
        .size(96.0, 72.0)
        .center()
        .radius(radius::SMALL)
        .fill(ui.c.control)
        .role("image")
        .label("Picture");
    match pixels {
        Some(pixels) => frame.pixels_fit(pixels, SurfaceFit::Fill),
        None => frame.child(icon(placeholder, ui.c.quiet)),
    }
}

/// A picture as large as fits the column.
pub fn picture(pixels: &Pixels) -> El {
    el().w_full()
        .h(RESULT_H)
        .radius(radius::SMALL)
        .role("image")
        .label("Picture")
        .pixels_fit(pixels, SurfaceFit::Fit)
}

/// A picture as large as the window lets it be, over everything. A press closes it.
pub fn picture_viewer<S: 'static>(ui: &Ui, picture: &Pixels, close: fn(&mut S)) -> El {
    let (w, h) = picture.size();
    let shown = el()
        .w_full()
        .h_full()
        .max_w(w as f32)
        .max_h(h as f32)
        .role("image")
        .label("Picture")
        .pixels_fit(picture, SurfaceFit::Fit);
    col()
        .key("viewer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(space::S5)
        .center()
        .fill(ui.c.canvas.alpha(0.92))
        .role("dialog")
        .label("Picture")
        .modal(true, close)
        .child(shown)
        .on_press(close)
}

/// Code with a button in its corner that copies all of it. With a mouse it shows when the
/// pointer is over the code.
fn copyable<S: 'static>(ui: &Ui, shown: El, code: &str, copy: Copier<S>) -> El {
    let code: Rc<str> = code.into();
    let button = icon_button(ui, &COPY, "Copy code")
        .key("copy-code")
        .pin(None, Some(space::S2), Some(space::S2), None)
        .fill(ui.c.raised)
        .border(1.0, ui.c.line)
        .hover_fill(ui.c.control)
        .group_opacity(ui.pick(0.0, 1.0), 1.0)
        .on_press(move |s: &mut S, tx: &mut Tx| copy(s, &code, tx));
    // One line alone is lower than a button for a finger.
    let shown = shown.min_h(ui.pick(0.0, 60.0)).justify_center();
    col().w_full().hover_group().child(shown).child(button)
}

/// Changes whether the lines of a block of code are wrapped, by its number.
pub type Flip<S> = Rc<dyn Fn(&mut S, usize)>;

/// What can be done with the blocks of code in Markdown.
pub struct CodeActions<S> {
    pub copy: Copier<S>,
    /// The blocks whose long lines scroll sideways instead of being wrapped.
    pub unwrapped: Vec<usize>,
    /// Changes that for one; without it they stay wrapped.
    pub flip: Option<Flip<S>>,
}

impl<S> CodeActions<S> {
    pub fn copy(copy: Copier<S>) -> Self {
        Self {
            copy,
            unwrapped: Vec::new(),
            flip: None,
        }
    }
}

/// A line this long is worth offering to wrap or not, whatever the width.
const LONG_LINE: usize = 72;

/// A block of code in Markdown under a line with its language and what can be done with it.
fn code_card<S: 'static>(
    ui: &Ui,
    card: El,
    code: &CodeFrame,
    copy: Copier<S>,
    flip: Option<Flip<S>>,
) -> El {
    let long = code.source.lines().any(|l| l.chars().count() > LONG_LINE);
    let index = code.index;
    let wrap = flip.filter(|_| long).map(|flip| {
        let label = if code.wrapped {
            "Don't wrap lines"
        } else {
            "Wrap lines"
        };
        mini_button(ui, &WRAP, label)
            .key("wrap-code")
            .on_press(move |s: &mut S| flip(s, index))
    });
    let source: Rc<str> = code.source.into();
    let copy = mini_button(ui, &COPY, "Copy code")
        .key("copy-code")
        .on_press(move |s: &mut S, tx: &mut Tx| copy(s, &source, tx));
    let language = text(code.language.unwrap_or_default())
        .font(ui.small())
        .color(ui.c.faint)
        .grow(1.0)
        .truncate();
    let head = row()
        .w_full()
        .pl(space::S4)
        .pr(space::S2)
        .pt(space::S1)
        .gap(2.0)
        .center_y()
        .child(language)
        .children(wrap)
        .child(copy);
    col()
        .key(format!("code-{index}"))
        .w_full()
        .radius(radius::CARD)
        .fill(ui.code_fill())
        .child(head)
        .child(card)
}

/// The links in Markdown, which can be dragged to another program, such as a browser.
pub struct Links<S> {
    /// The one the pointer is on.
    pub over: Option<String>,
    /// Is told when that changes.
    pub enter: fn(&mut S, Option<&str>),
    /// The pointer is on a selected part of it, so a drag carries the selection.
    pub selected: bool,
    /// Is told when that may have changed.
    pub select: fn(&mut S, bool),
    /// Is told the words of that one, to have a `drag_chip` with them drawn.
    pub named: fn(&mut S, &Ui, &str, &mut Tx),
    /// That, once it is drawn: it is under the pointer while the link is dragged.
    pub picture: fn(&S) -> Option<DragImage>,
}

/// The room that `drag_chip` is drawn in, in points.
pub const DRAG_CHIP: (f32, f32) = (332.0, 44.0);

/// A link or selected text while it is dragged to another program. The pointer is at its top left
/// corner, with a gap so that it doesn't hide the words. The gap is in the picture, as not every
/// desktop heeds where a picture is asked to be.
pub fn drag_chip(ui: &Ui, words: &str) -> El {
    let words = text(words).font(ui.reading()).color(ui.c.text).truncate();
    let chip = row()
        .h_full()
        .max_w_full()
        .px(space::S3)
        .center_y()
        .radius(radius::SMALL)
        .fill(ui.c.raised)
        .border(1.0, ui.c.line)
        .child(words);
    row()
        .size(DRAG_CHIP.0, DRAG_CHIP.1)
        .pt(space::S3)
        .pl(space::S3)
        .child(chip)
}

/// For a drag that starts before its picture is there. Without one Rune shows all of the text.
fn no_picture() -> Option<DragImage> {
    DragImage::rgba(1, 1, &[0; 4])
}

fn holds_link(el: &El, url: &str) -> bool {
    has_link(el, url)
        || el.children.iter().any(|child| holds_link(child, url))
        || el
            .memo_children()
            .is_some_and(|kept| kept.children.iter().any(|child| holds_link(child, url)))
}

fn has_link(el: &El, url: &str) -> bool {
    let links = el.text.as_ref().map(|t| &t.cold.links);
    links.is_some_and(|links| links.iter().any(|l| &*l.id == url))
}

/// The words of the link `url` that has the byte `at` of the text.
fn link_words(el: &El, url: &str) -> impl Fn(usize) -> Option<String> + 'static {
    let mut found = Vec::new();
    if let Some(t) = &el.text {
        for l in t.cold.links.iter().filter(|l| l.id == url) {
            let range = l.start as usize..l.end as usize;
            let words = t.content.get(range.clone()).unwrap_or_default();
            let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
            found.push((range, if words.is_empty() { url.into() } else { words }));
        }
    }
    move |at| {
        let on = found.iter().find(|(range, _)| range.contains(&at));
        on.map(|(_, words)| words.clone())
    }
}

/// Whether the byte `at` of the text `content` under the pointer is selected. Items of a list have
/// no keys, so of two that say the same it can't tell which one is.
fn is_selected(content: &str, at: usize, tx: &Tx) -> bool {
    let under_pointer = |t: &SelectedText| {
        let keys = t.path().split('/').filter(|part| !part.starts_with('#'));
        tx.is_hovered(&keys.collect::<Vec<_>>().join("/"))
    };
    let covers = |t: &SelectedText| {
        let range = t.range();
        range.contains(&at)
            && t.len() == content.len()
            && content.get(range) == Some(t.text())
            && under_pointer(t)
    };
    tx.text_selection()
        .is_some_and(|selection| selection.texts.iter().any(covers))
}

/// Has the text with the link `url` carry it when it is dragged. All of the text would be, so
/// this is only for while the pointer is on that link: elsewhere a drag selects. Rune drags the
/// selection by itself, unless the text there carries something.
fn carries_link<S: 'static>(mut el: El, url: &str, ui: &Ui, links: &Links<S>) -> El {
    if !holds_link(&el, url) {
        return el;
    }
    // Rune keeps lists, tables and quotes that are done, and their children aren't in `children`.
    el.expand_memo();
    el.children = std::mem::take(&mut el.children)
        .into_iter()
        .map(|child| carries_link(child, url, ui, links))
        .collect();
    if !has_link(&el, url) {
        return el;
    }
    let (ui, named, picture, select) = (*ui, links.named, links.picture, links.select);
    let words = link_words(&el, url);
    let content = el.text.as_ref().map(|t| t.content.to_string());
    let content = content.unwrap_or_default();
    let url = url.to_owned();
    let el = el.on_hover_offset(move |s: &mut S, at, tx| {
        // Nothing is told while a button is down.
        let Some(at) = at else { return };
        select(s, is_selected(&content, at, tx));
        if let Some(words) = words(at) {
            named(s, &ui, &words, tx);
        }
    });
    if links.selected {
        return el;
    }
    el.drag_out(move |s: &S| {
        let item = DragItem::new().url(&url);
        Some(match picture(s).or_else(no_picture) {
            Some(image) => item.image(image),
            None => item,
        })
    })
}

fn markdown<S: 'static>(
    ui: &Ui,
    source: &Arc<str>,
    streaming: bool,
    code: CodeActions<S>,
    enter: fn(&mut S, Option<&str>),
) -> Markdown {
    let look = *ui;
    let (copy, flip, unwrapped) = (code.copy, code.flip, code.unwrapped);
    let state = format!("{look:?}{unwrapped:?}");
    Markdown::from_shared(source.clone())
        .code_frame(move |card, code| code_card(&look, card, code, copy, flip.clone()))
        // What the frame looks like, so that code that is done isn't drawn again and again.
        .code_frame_key(&state)
        .code_wrap(move |block, _| !unwrapped.contains(&block))
        .code_wrap_key(&state)
        .selectable(true)
        .streaming(streaming)
        .scroll_wide(true)
        .on_link_hover(move |s: &mut S, url, _, _| enter(s, url))
        .on_link_hover_key(())
        .on_link_tx(|_: &mut S, url, tx: &mut Tx| {
            if let Err(e) = tx.open_url(url) {
                log::warn!("{url}: {e:?}");
            }
        })
}

fn linked<S: 'static>(ui: &Ui, prose: El, links: &Links<S>) -> El {
    col().w_full().child(match &links.over {
        Some(url) => carries_link(prose, url, ui, links),
        None => prose,
    })
}

/// What claude says, as Markdown.
#[allow(clippy::too_many_arguments)]
pub fn prose<S: 'static>(
    ui: &Ui,
    source: &Arc<str>,
    streaming: bool,
    seek: Seek,
    pictures: impl Fn(&str) -> Option<Image> + 'static,
    open: fn(&mut S, &str),
    code: CodeActions<S>,
    links: Links<S>,
) -> El {
    let prose = markdown::<S>(ui, source, streaming, code, links.enter)
        .images(pictures)
        .image_frame(move |picture, frame| {
            let source = frame.src.to_owned();
            picture.on_press(move |s: &mut S| open(s, &source))
        });
    let marked = seek.mark(ui, source, prose);
    linked(ui, marked.render(&ui.prose()), &links)
}

/// Markdown in a card or a panel, at the size of the text around it.
pub fn small_prose<S: 'static>(
    ui: &Ui,
    source: &Arc<str>,
    seek: Seek,
    copy: Copier<S>,
    links: Links<S>,
) -> El {
    let marked = seek.mark(
        ui,
        source,
        markdown::<S>(ui, source, false, CodeActions::copy(copy), links.enter),
    );
    linked(ui, marked.render(&ui.small_prose()), &links)
}

/// Words to mark, the `now`th more than the others.
#[derive(Clone, Copy, Default)]
pub struct Seek<'a> {
    pub query: &'a str,
    pub now: Option<usize>,
}

impl Seek<'_> {
    pub fn count(&self, source: &str) -> usize {
        Markdown::find(source, self.query, Case::Insensitive).len()
    }

    fn mark(&self, ui: &Ui, source: &str, markdown: Markdown) -> Markdown {
        if self.query.is_empty() {
            return markdown;
        }
        let found = Markdown::find(source, self.query, Case::Insensitive);
        markdown.highlights(found.into_iter().enumerate().map(|(i, at)| {
            let look = Highlight::new();
            let look = if self.now == Some(i) {
                let look = look.bg(ui.c.button);
                look.color(ui.c.button_text).key(FOUND)
            } else {
                look.bg(ui.c.quiet.alpha(0.35))
            };
            (at, look)
        }))
    }
}

fn chevron(ui: &Ui, open: bool) -> El {
    let turn = if open { FRAC_PI_2 } else { 0.0 };
    small_icon(&CHEVRON_RIGHT, ui.c.faint).rotate(turn)
}

/// A quiet line that unfolds what is under it.
pub fn disclosure(ui: &Ui, lead: Option<&'static Icon>, label: &str, open: bool) -> El {
    let mut line = row()
        .self_start()
        .h(ui.pick(21.0, 32.0))
        .gap(6.0)
        .center_y()
        .radius(radius::SMALL)
        .hover_group()
        .role("button")
        .label(label)
        .expanded(open);
    if let Some(lead) = lead {
        line = line.child(icon(lead, ui.c.quiet).group_color(ui.c.text));
    }
    line.child(
        text(label)
            .font(ui.body())
            .color(ui.c.quiet)
            .group_color(ui.c.text),
    )
    .child(chevron(ui, open))
}

/// Holds what a `disclosure` unfolds, along a hairline.
pub fn nest(ui: &Ui, rows: impl IntoIterator<Item = El>) -> El {
    let line = el().pin(Some(0.0), Some(0.0), None, Some(0.0));
    col().w_full().pt(space::S2).pl(2.0).child(
        col()
            .w_full()
            .pl(15.0)
            .child(line.w(1.0).fill(ui.c.line))
            .children(rows),
    )
}

/// What claude thought.
pub fn thought(ui: &Ui, words: &str) -> El {
    row().w_full().gap(space::S2).children([text(words)
        .font(ui.body())
        .color(ui.c.quiet)
        .wrap()
        .grow(1.0)
        .selectable(true)])
}

/// The same between two tools, where it needs its own mark.
pub fn thought_step(ui: &Ui, words: &str) -> El {
    row()
        .w_full()
        .py(space::S1)
        .gap(space::S2)
        .items_start()
        .child(row().pt(2.0).child(icon(&BRAIN, ui.c.faint)))
        .child(thought(ui, words))
}

pub struct ToolLine<'a> {
    pub icon: &'static Icon,
    pub name: &'a str,
    pub arg: &'a str,
    /// Lines added and removed.
    pub changes: Option<(usize, usize)>,
    /// What the user said to it, if that was asked.
    pub verdict: Option<&'a str>,
    /// How it ended, if not well.
    pub trouble: Option<&'a str>,
    /// `None` when there is nothing to unfold.
    pub open: Option<bool>,
}

/// One thing a tool did.
pub fn tool_row(ui: &Ui, t: &ToolLine) -> El {
    let mut line = row()
        .w_full()
        .h(ui.pick(28.0, 36.0))
        .gap(space::S2)
        .center_y()
        .child(icon(t.icon, ui.c.faint))
        .child(text(t.name).font(ui.body_strong()).color(ui.c.text))
        .child(
            text(t.arg)
                .font(ui.small_code())
                .color(ui.c.quiet)
                .min_w(0.0)
                .shrink()
                .truncate_fade(),
        );
    if let Some((added, removed)) = t.changes {
        let count = |sign: &str, n: usize| text(format!("{sign}{n}")).font(ui.small_code());
        line = line.child(count("+", added).color(ui.c.add));
        if removed > 0 {
            line = line.child(count("-", removed).color(ui.c.del));
        }
    }
    if let Some(verdict) = t.verdict {
        line = line.child(text(verdict).font(ui.small()).color(ui.c.faint));
    }
    if let Some(trouble) = t.trouble {
        line = line.child(text(trouble).font(ui.small()).color(ui.c.del));
    }
    match t.open {
        Some(open) => line
            .role("button")
            .label(format!("{} {}", t.name, t.arg))
            .expanded(open)
            .child(chevron(ui, open)),
        None => line,
    }
}

fn framed(ui: &Ui, inside: El) -> El {
    col()
        .w_full()
        .max_h(RESULT_H)
        .radius(radius::CARD)
        .fill(ui.code_fill())
        .clip_rounded(radius::CARD)
        .child(inside.min_h(0.0).shrink())
}

fn block(frame: El) -> El {
    col().w_full().pt(space::S1).pb(space::S2).child(frame)
}

fn too_long(ui: &Ui, left: usize) -> El {
    text(format!("{left} more lines"))
        .font(ui.small())
        .color(ui.c.faint)
        .px(space::S3)
}

/// Code, a command or what a tool printed, as it is.
pub fn code_block<S: 'static>(ui: &Ui, code: &str, copy: Copier<S>) -> El {
    let code = code.trim_end();
    let end = code.match_indices('\n').nth(MOST_LINES - 1);
    let shown = end.map_or(code, |(i, _)| &code[..i]);
    let mut inside = col().key("code").w_full().py(space::S3).scroll_xy().child(
        text(shown)
            .key("lines")
            .font(ui.code())
            .color(ui.c.text)
            .nowrap()
            .px(space::S4)
            .selectable(true),
    );
    let left = code[shown.len()..].matches('\n').count();
    if left > 0 {
        inside = inside.child(too_long(ui, left));
    }
    block(copyable(ui, framed(ui, inside), code, copy))
}

/// The lines a change took out and put in.
pub fn diff_block(ui: &Ui, diff: &Diff) -> El {
    let line = |(op, words): &(Op, String)| {
        let (mark, tint) = match op {
            Op::Same => (' ', None),
            Op::Add => ('+', Some(ui.c.add)),
            Op::Del => ('-', Some(ui.c.del)),
        };
        let line = row()
            .min_w_frac(1.0)
            .pl(space::S3 + 2.0)
            .pr(space::S3)
            .child(
                text(format!("{mark} {words}"))
                    .font(ui.code())
                    .color(ui.c.text)
                    .nowrap()
                    .selectable(true),
            );
        match tint {
            Some(tint) => line.fill(tint.alpha(0.13)).child(
                el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                    .w(2.0)
                    .fill(tint),
            ),
            None => line,
        }
    };
    let mut lines = col()
        .min_w_frac(1.0)
        .children(diff.lines.iter().take(MOST_LINES).map(line));
    if diff.lines.len() > MOST_LINES {
        lines = lines.child(too_long(ui, diff.lines.len() - MOST_LINES));
    }
    block(framed(
        ui,
        col()
            .key("diff")
            .w_full()
            .py(space::S2)
            .scroll_xy()
            .child(lines),
    ))
}

/// A message from another session; `body` when it is unfolded.
pub fn peer_card(ui: &Ui, head: El, body: Option<El>) -> El {
    let card = col()
        .w_full()
        .radius(radius::CARD)
        .border(1.0, ui.c.line)
        .child(head);
    match body {
        Some(body) => card.child(
            col()
                .w_full()
                .pl(36.0)
                .pr(space::S3)
                .pb(space::S3)
                .child(body),
        ),
        None => card,
    }
}

/// Who sent it, and how it starts while the rest is folded away.
pub fn peer_head(ui: &Ui, from: &str, first_line: &str, open: bool) -> El {
    let start = if open { "" } else { first_line };
    row()
        .w_full()
        .px(space::S3)
        .py(9.0)
        .gap(space::S2)
        .center_y()
        .role("button")
        .label(format!("Message from {from}"))
        .expanded(open)
        .child(icon(&CHAT, ui.c.quiet))
        .child(text(from).font(ui.body_strong()).color(ui.c.text))
        .child(
            text(start)
                .font(ui.body())
                .color(ui.c.quiet)
                .grow(1.0)
                .truncate_fade(),
        )
        .child(chevron(ui, open))
}

/// What claude is doing right now.
pub fn live_line(ui: &Ui, doing: &str) -> El {
    row()
        .w_full()
        .h(21.0)
        .gap(10.0)
        .center_y()
        .role("status")
        .child(working_mark(ui))
        .child(
            text(doing)
                .font(ui.body())
                .color(ui.c.quiet)
                .grow(1.0)
                .truncate_fade(),
        )
}

/// Something that happened to the conversation, in the middle of it.
pub fn event_line(ui: &Ui, words: &str, error: bool) -> El {
    let color = if error { ui.c.del } else { ui.c.quiet };
    text(words)
        .font(ui.body())
        .color(color)
        .w_full()
        .wrap()
        .selectable(true)
}

/// An `event_line` with something to press at its end.
pub fn event_with(line: El, action: El) -> El {
    col()
        .w_full()
        .items_start()
        .gap(space::S1)
        .child(line)
        .child(action)
}

/// Parts of one entry, one under the other.
pub fn stack(parts: impl IntoIterator<Item = El>) -> El {
    col().w_full().children(parts)
}

/// When a reply came, under it.
pub fn under_reply(ui: &Ui, time: &str) -> El {
    row()
        .w_full()
        .pt(space::S1)
        .child(text(time).font(ui.small()).color(ui.c.faint))
}

/// When a message was sent, under it.
pub fn under_bubble(ui: &Ui, time: &str) -> El {
    row()
        .w_full()
        .justify_end()
        .pt(space::S1)
        .child(text(time).font(ui.small()).color(ui.c.faint))
}

/// What claude asked and what the user answered.
pub fn answers_card<'a>(ui: &Ui, pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> El {
    let words = |words: &str, font, color| {
        let words = text(words).font(font).color(color);
        words.w_full().wrap_anywhere().selectable(true)
    };
    let pair = |(question, answer): (&str, &str)| {
        col()
            .w_full()
            .gap(2.0)
            .child(words(question, ui.body(), ui.c.quiet))
            .child(words(answer, ui.body_strong(), ui.c.text))
    };
    col()
        .w_full()
        .px(space::S4)
        .py(space::S3)
        .gap(space::S3)
        .radius(radius::CARD)
        .border(1.0, ui.c.line)
        .children(pairs.into_iter().map(pair))
}

/// Things to do, each with how far along it is.
pub fn todo_list<'a>(ui: &Ui, todos: impl IntoIterator<Item = (&'a str, &'a str)>) -> El {
    let line = |(state, what): (&str, &str)| {
        let state = text(state).font(ui.small()).color(ui.c.faint).w(36.0);
        row()
            .w_full()
            .gap(space::S2)
            .items_start()
            .child(state)
            .child(
                text(what)
                    .font(ui.body())
                    .color(ui.c.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            )
    };
    let lines = todos.into_iter().map(line);
    col()
        .w_full()
        .gap(space::S1)
        .pt(space::S1)
        .pb(space::S2)
        .children(lines)
}

/// Takes no room.
pub fn nothing() -> El {
    el()
}

#[cfg(test)]
mod tests {
    use rune::{Color, Cx, Env, Runtime, WheelEvent};

    use super::*;
    use crate::theme::{DEFAULT_THEME, builtin};

    #[test]
    fn a_copy_button_stays_inside_a_single_line() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            let ui = Ui::new(&builtin()[DEFAULT_THEME], 390.0);
            let code = code_block::<()>(&ui, "one line", |_, _, _| {});
            col()
                .w_full()
                .child(code)
                .child(el().key("after").size(10.0, 10.0))
        }
        let mut rt = Runtime::new((), view, (390.0, 600.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let elements = rt.elements();
        let rect = |key: &str| {
            let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
            found.unwrap().rect
        };
        let [_, y, _, h] = rect("copy-code");
        assert!(y + h < rect("after")[1], "{y} {h}");
    }

    #[test]
    fn long_code_scrolls_under_its_button() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            let ui = Ui::new(&builtin()[DEFAULT_THEME], 800.0);
            let code = "a line\n".repeat(100);
            col()
                .w_full()
                .child(code_block::<()>(&ui, &code, |_, _, _| {}))
                .child(el().key("after").size(10.0, 10.0))
        }
        let mut rt = Runtime::new((), view, (800.0, 600.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let after = rt.find("after").unwrap().1;
        assert!(after > RESULT_H && after < RESULT_H + 40.0, "{after}");
        let before = rt.find("lines").unwrap().1;
        rt.pointer_move(200.0, 150.0);
        rt.wheel_event(WheelEvent::new(0.0, -200.0).at(200.0, 150.0));
        for i in 1..30 {
            rt.frame(f64::from(i) * 0.02);
        }
        let now = rt.find("lines").unwrap().1;
        assert!(now < before - 100.0, "{before} {now}");
    }

    fn colors(el: &El, found: &mut Vec<Color>) {
        if let Some(spans) = el.text.as_ref().and_then(|t| t.spans.as_color_spans()) {
            found.extend(spans.iter().map(|s| s.color));
        }
        el.children.iter().for_each(|child| colors(child, found));
    }

    fn colors_of(ui: &Ui, fence: &str) -> Vec<Color> {
        let source = format!("```{fence}\n// Why\nlet name = say(\"hi\", 25);\n```").into();
        let code = CodeActions::<()>::copy(|_, _, _| {});
        let shown = markdown(ui, &source, false, code, |_, _| {}).render(&ui.prose());
        let mut found = Vec::new();
        colors(&shown, &mut found);
        found
    }

    #[test]
    fn code_is_colored_when_it_says_its_language() {
        for (id, theme) in &builtin() {
            let ui = Ui::new(theme, 800.0);
            let mut found = colors_of(&ui, "rust");
            found.dedup();
            assert!(found.len() > 4, "{id}: {found:?}");
            assert_eq!(colors_of(&ui, "text"), []);
            for color in found {
                let (a, b) = (color.luminance(), ui.code_fill().luminance());
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(contrast >= 4.0, "{id}: {color:?} {contrast}");
            }
        }
    }
}
