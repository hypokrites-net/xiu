//! What a screen reader learns about the pages, and what it can do there. Every action is one
//! that a click on a row, the arrows or typing do too, and needs a page that was drawn.
use super::{Choice, KeyboardPage, Page};
use xiu_core::grid::Margins;
use xiu_core::line::LineEditor;
use xiu_core::menu::{self, Menu, preferences::Stage};
use xiu_core::scene::Grid;
use xiu_core::shell::{Shell, View};
use xiu_term::layout::Layout;

/// A choice of the Menu or the Keyboard page.
pub(crate) struct Offer {
    pub choice: Choice,
    pub name: &'static str,
    /// For one of several that exclude each other.
    pub chosen: Option<bool>,
    /// Whether Enter or the arrows start from it.
    pub focused: bool,
    /// The first cell and the size of its label in rows and columns, while it is in sight.
    pub cells: Option<(usize, usize, usize, usize)>,
}

pub(crate) enum Shown<'a> {
    Preferences {
        menu: &'a Menu,
        layout: &'a menu::Layout,
        /// What the first row edits.
        line: Option<&'a LineEditor>,
        stage: Stage,
    },
    Offers {
        name: &'static str,
        offers: Vec<Offer>,
        scrolls: bool,
        /// The panel the page is drawn as, on the text, with its lines under the heading.
        sheet: Option<&'a menu::Layout>,
    },
}

impl KeyboardPage {
    /// The open page as it was last drawn. `layout` is the one the keys have now.
    pub fn shown(&self, layout: Layout) -> Option<Shown<'_>> {
        let (name, offers) = match self.page {
            Page::Closed => return None,
            Page::Preferences => {
                let panel = self.panel.as_ref()?;
                return Some(Shown::Preferences {
                    menu: &panel.state.menu,
                    layout: panel.presented.as_ref()?,
                    line: panel.state.line(),
                    stage: panel.state.stage(),
                });
            }
            Page::Menu => (
                "Menu",
                [
                    (Choice::Keyboard, "Keyboard", !self.sessions_focused),
                    (
                        Choice::Preferences,
                        "Sessions & Preferences",
                        self.sessions_focused,
                    ),
                ]
                .map(|(choice, name, focused)| (choice, name, None, focused))
                .to_vec(),
            ),
            Page::Keyboard => {
                let back = self.panel.is_some().then_some((
                    Choice::Preferences,
                    "Back to Sessions & Preferences",
                    None,
                    false,
                ));
                let layouts = Layout::ALL
                    .into_iter()
                    .map(|l| (Choice::Layout(l), l.label(), Some(l == layout), l == layout));
                ("Keyboard", back.into_iter().chain(layouts).collect())
            }
        };
        Some(Shown::Offers {
            name,
            offers: offers
                .into_iter()
                .map(|(choice, name, chosen, focused)| Offer {
                    choice,
                    name,
                    chosen,
                    focused,
                    cells: self.cells(choice),
                })
                .collect(),
            scrolls: self.max_scroll > 0,
            sheet: self.sheet.as_ref().map(|(layout, _)| layout),
        })
    }

    /// The lines of the chart as the panel shows them and where: read in place of the text
    /// under the panel, which is not the page's.
    pub fn spoken_sheet(&self, cell: xiu_core::grid::CellSize) -> Option<(View, Grid)> {
        let (layout, lines) = self
            .sheet
            .as_ref()
            .filter(|_| self.page == Page::Keyboard)?;
        let first = layout.title.get(1)?;
        let grid = Grid {
            cell,
            margins: Margins {
                left: first.x,
                top: first.y,
                right: 0,
                bottom: 0,
            },
            cols: (first.width / cell.width.max(1)) as usize,
            rows: layout.title.len() - 1,
        };
        let view = View {
            rows: lines.clone(),
            cursor: None,
            underlines: Vec::new(),
        };
        Some((view, grid))
    }

    /// A label wider than the window goes on in the rows below.
    fn cells(&self, choice: Choice) -> Option<(usize, usize, usize, usize)> {
        let mut parts = self.targets.iter().filter(|t| t.choice == choice);
        let first = parts.next()?;
        let (last, end) = parts.fold((first.row, first.end), |(_, end), t| {
            (t.row, end.max(t.end))
        });
        Some((
            first.row,
            first.start,
            last + 1 - first.row,
            end - first.start,
        ))
    }

    fn row(&self, id: &str) -> Option<usize> {
        let panel = self.panel.as_ref().filter(|_| self.in_preferences())?;
        panel.presented.as_ref()?;
        panel.state.menu.items.iter().position(|row| row.id == id)
    }

    /// As Enter on the row.
    pub fn press_row(&mut self, shell: &mut Shell, id: &str) -> bool {
        let Some(row) = self.row(id) else {
            return false;
        };
        if !self.sync(shell) {
            self.enter_row(shell, row);
        }
        true
    }

    /// As a click on `‹` of the row, or on `›`, which is more.
    pub fn press_arrow(&mut self, shell: &mut Shell, id: &str, more: bool) -> bool {
        self.clicked = self.row(id).map(|row| Choice::Arrow(row, more));
        let found = self.clicked.is_some();
        if found {
            self.click(shell);
        }
        found
    }

    /// As the arrows.
    pub fn go_to_row(&mut self, id: &str) -> bool {
        let row = self.row(id);
        if let (Some(row), Some(panel)) = (row, &mut self.panel) {
            panel.state.menu.focus = row;
        }
        row.is_some()
    }

    /// Which panel of the preferences is open, while they are.
    pub fn stage(&self) -> Option<Stage> {
        let panel = self.panel.as_ref().filter(|_| self.in_preferences())?;
        Some(panel.state.stage())
    }

    pub fn go_to_editor(&mut self) -> bool {
        let editing = self.editing();
        if let Some(panel) = self.panel.as_mut().filter(|_| editing) {
            panel.state.menu.focus = 0;
        }
        editing
    }

    pub fn line_editor(&mut self, shell: &Shell) -> Option<&mut LineEditor> {
        if !self.editing() || self.sync(shell) {
            return None;
        }
        self.panel.as_mut()?.state.editor()
    }

    /// Selects the line in the editor and types over it.
    pub fn replace_line(&mut self, shell: &Shell, text: &str) -> bool {
        if !self.editing() || self.sync(shell) {
            return false;
        }
        let state = &mut self.panel.as_mut().unwrap().state;
        state.menu.focus = 0;
        if let Some(edit) = state.editor() {
            edit.key("a", true, false);
            if text.is_empty() {
                edit.delete();
            }
        }
        self.insert(shell, text);
        true
    }

    /// As a click on the label. The layout to select, if it is one.
    pub fn choose(&mut self, choice: Choice) -> Option<Layout> {
        self.activate(choice)
    }

    /// As the wheel, `rows` down. Preferences move by their rows instead.
    pub fn roll(&mut self, rows: isize) {
        if self.page != Page::Preferences {
            self.scroll_by(rows);
        }
    }

    /// The rows of a full page.
    pub fn page_rows(&self) -> usize {
        self.height.max(1)
    }
}
