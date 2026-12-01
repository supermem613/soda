use super::*;

pub(super) struct CrosstermTerminal {
    stdout: Stdout,
    session: TerminalSessionState,
}

pub(super) struct ReviewDrawInput<'a> {
    pub(super) review: &'a InteractiveReview,
    pub(super) selection: &'a ReviewSelection,
    pub(super) navigation: &'a ReviewFileNavigation,
    pub(super) viewport: &'a mut ReviewViewport,
    pub(super) status: &'a str,
    pub(super) live: &'a ReviewLiveSnapshot,
    pub(super) thread_panel: &'a ReviewThreadPanel,
}

impl CrosstermTerminal {
    pub(super) fn new() -> Self {
        Self {
            stdout: io::stdout(),
            session: TerminalSessionState::default(),
        }
    }

    pub(super) fn draw(&mut self, input: ReviewDrawInput<'_>) -> Result<(), String> {
        let ReviewDrawInput {
            review,
            selection,
            navigation,
            viewport,
            status,
            live,
            thread_panel,
        } = input;
        let (width, height) = terminal::size()
            .map_err(|error| format!("soda: cannot read terminal size: {error}"))?;
        queue!(self.stdout, MoveTo(0, 0), Clear(ClearType::All))
            .map_err(|error| format!("soda: cannot clear terminal: {error}"))?;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let layout = review_terminal_layout(width, height, thread_panel.is_open());
        let projection =
            navigation.project(&review.records, selection, usize::from(layout.body_height))?;
        let selected = selection.selected(&review.records)?;
        let filter_status = if navigation.query().trim().is_empty() {
            String::new()
        } else {
            format!(" | {}/{} visible", projection.visible, projection.total)
        };
        let header = format!(
            "sd tdiff | {} | {}{}",
            review.source_label(),
            projection.completeness,
            filter_status
        );
        self.write_row(0, &header, width, Some(Color::Cyan), true)?;
        if height > 1 {
            self.write_row(
                1,
                "j/k files  [/] collapse/expand  / filter  arrows/Page/Home/End scroll  L Live  u reload  h source  a/c/r/R/s/o/x actions  t/n/m/y/d threads  q/Esc exit",
                width,
                Some(Color::DarkGrey),
                false,
            )?;
        }
        if height > 2 {
            let selected_label = selected
                .map(|record| {
                    format!(
                        "{} [{}]",
                        sanitize_terminal_text(record_path(record)),
                        sanitize_terminal_text(record_changelist(record))
                    )
                })
                .unwrap_or_else(|| "no review files".to_owned());
            self.write_row(2, &selected_label, width, Some(Color::White), true)?;
        }
        let overlay_rows = thread_overlay_rows(thread_panel, selected.map(record_path), width);
        let overlay_height = u16::try_from(overlay_rows.len())
            .unwrap_or(u16::MAX)
            .min(layout.chrome_height.saturating_sub(4));
        let diff = selected
            .and_then(|record| record.get("diff"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let lines = diff.lines().collect::<Vec<_>>();
        viewport.reconcile(lines.len(), usize::from(layout.body_height));
        let selected_id = selection.key();
        for body_row in 0..layout.body_height {
            let navigation_index = projection.scroll_offset + usize::from(body_row);
            let navigation_row = projection.rows.get(navigation_index);
            let navigation_selected = projection.selected_row == Some(navigation_index);
            let diff_line = lines
                .get(viewport.offset() + usize::from(body_row))
                .copied()
                .unwrap_or("");
            self.write_body_row(
                3 + body_row,
                layout,
                navigation_row,
                navigation_selected,
                selected_id,
                diff_line,
            )?;
        }
        let overlay_start = 3 + layout.body_height;
        for (index, row) in overlay_rows
            .iter()
            .take(usize::from(overlay_height))
            .enumerate()
        {
            let (color, bold) = match index {
                0 | 4 => (Some(Color::DarkGrey), false),
                1 => (Some(Color::Cyan), true),
                2 => (Some(Color::White), true),
                3 => (Some(Color::Yellow), false),
                _ => (None, false),
            };
            self.write_row(
                overlay_start + u16::try_from(index).unwrap_or(u16::MAX),
                row,
                width,
                color,
                bold,
            )?;
        }
        let status = format!("{status} | {}", format_live_status(live));
        self.write_row(
            height - 1,
            &status,
            width,
            Some(if status.starts_with("soda:") {
                Color::Red
            } else {
                Color::Yellow
            }),
            false,
        )?;
        self.stdout
            .flush()
            .map_err(|error| format!("soda: cannot draw terminal review: {error}"))
    }

    fn write_body_row(
        &mut self,
        row: u16,
        layout: ReviewTerminalLayout,
        navigation_row: Option<&ReviewPathTreeFlatRow>,
        navigation_selected: bool,
        selected_id: Option<&str>,
        diff_line: &str,
    ) -> Result<(), String> {
        queue!(self.stdout, MoveTo(0, row), Clear(ClearType::CurrentLine))
            .map_err(|error| format!("soda: cannot draw terminal row: {error}"))?;
        if layout.navigation_width > 0 {
            let navigation_text = navigation_row
                .map(|row| navigation_row_text(row, selected_id))
                .unwrap_or_default();
            let navigation_text = fit_to_width(&navigation_text, layout.navigation_width);
            queue!(
                self.stdout,
                SetForegroundColor(if navigation_selected {
                    Color::White
                } else {
                    Color::DarkGrey
                }),
                SetAttribute(if navigation_selected {
                    Attribute::Bold
                } else {
                    Attribute::Reset
                }),
                Print(navigation_text),
                SetAttribute(Attribute::Reset),
                ResetColor
            )
            .map_err(|error| format!("soda: cannot draw file hierarchy: {error}"))?;
        }
        if layout.separator_width > 0 {
            queue!(
                self.stdout,
                SetForegroundColor(Color::DarkGrey),
                Print("|"),
                ResetColor
            )
            .map_err(|error| format!("soda: cannot draw terminal separator: {error}"))?;
        }
        let diff_color = if diff_line.starts_with('+') && !diff_line.starts_with("+++") {
            Some(Color::Green)
        } else if diff_line.starts_with('-') && !diff_line.starts_with("---") {
            Some(Color::Red)
        } else if diff_line.starts_with("@@") {
            Some(Color::Cyan)
        } else {
            None
        };
        if let Some(color) = diff_color {
            queue!(self.stdout, SetForegroundColor(color))
                .map_err(|error| format!("soda: cannot set terminal color: {error}"))?;
        }
        queue!(
            self.stdout,
            Print(truncate_to_width(
                &sanitize_terminal_text(diff_line),
                layout.diff_width
            )),
            ResetColor
        )
        .map_err(|error| format!("soda: cannot draw terminal diff: {error}"))
    }

    fn write_row(
        &mut self,
        row: u16,
        text: &str,
        width: u16,
        color: Option<Color>,
        bold: bool,
    ) -> Result<(), String> {
        let text = truncate_to_width(&sanitize_terminal_text(text), width);
        queue!(self.stdout, MoveTo(0, row), Clear(ClearType::CurrentLine))
            .map_err(|error| format!("soda: cannot draw terminal row: {error}"))?;
        if let Some(color) = color {
            queue!(self.stdout, SetForegroundColor(color))
                .map_err(|error| format!("soda: cannot set terminal color: {error}"))?;
        }
        if bold {
            queue!(self.stdout, SetAttribute(Attribute::Bold))
                .map_err(|error| format!("soda: cannot set terminal style: {error}"))?;
        }
        queue!(
            self.stdout,
            Print(text),
            SetAttribute(Attribute::Reset),
            ResetColor
        )
        .map_err(|error| format!("soda: cannot draw terminal text: {error}"))
    }

    pub(super) fn content_height(&self, thread_panel_open: bool) -> Result<usize, String> {
        let (width, height) = terminal::size()
            .map_err(|error| format!("soda: cannot read terminal size: {error}"))?;
        Ok(usize::from(
            review_terminal_layout(width, height, thread_panel_open).body_height,
        ))
    }

    pub(super) fn next_command(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<InteractiveCommand>, String> {
        loop {
            if !event::poll(timeout)
                .map_err(|error| format!("soda: cannot poll terminal input: {error}"))?
            {
                return Ok(None);
            }
            let event = event::read()
                .map_err(|error| format!("soda: cannot read terminal input: {error}"))?;
            if let Event::Key(key) = event {
                if let Some(command) = command_for_key(key) {
                    return Ok(Some(command));
                }
            }
        }
    }

    pub(super) fn prompt(&mut self, label: &str) -> Result<String, String> {
        terminal::disable_raw_mode()
            .map_err(|error| format!("soda: cannot pause terminal input: {error}"))?;
        let prompt_result = (|| -> Result<String, String> {
            let (_, height) = terminal::size()
                .map_err(|error| format!("soda: cannot read terminal size: {error}"))?;
            queue!(
                self.stdout,
                Show,
                MoveTo(0, height.saturating_sub(1)),
                Clear(ClearType::CurrentLine),
                Print(format!("{}: ", sanitize_terminal_text(label)))
            )
            .map_err(|error| format!("soda: cannot draw terminal prompt: {error}"))?;
            self.stdout
                .flush()
                .map_err(|error| format!("soda: cannot flush terminal prompt: {error}"))?;
            let mut value = String::new();
            io::stdin()
                .read_line(&mut value)
                .map_err(|error| format!("soda: cannot read terminal prompt: {error}"))?;
            Ok(value.trim().to_owned())
        })();
        let raw_result = terminal::enable_raw_mode()
            .map_err(|error| format!("soda: cannot resume terminal input: {error}"));
        let hide_result = execute!(self.stdout, Hide)
            .map_err(|error| format!("soda: cannot hide terminal cursor: {error}"));
        match (prompt_result, raw_result, hide_result) {
            (Ok(value), Ok(()), Ok(())) => Ok(value),
            (Err(error), _, _) => Err(error),
            (Ok(_), Err(error), _) => Err(error),
            (Ok(_), Ok(()), Err(error)) => Err(error),
        }
    }

    pub(super) fn confirm(&mut self, label: &str) -> Result<bool, String> {
        let (_, height) = terminal::size()
            .map_err(|error| format!("soda: cannot read terminal size: {error}"))?;
        queue!(
            self.stdout,
            MoveTo(0, height.saturating_sub(1)),
            Clear(ClearType::CurrentLine),
            Print(format!("{} [y/N] ", sanitize_terminal_text(label)))
        )
        .map_err(|error| format!("soda: cannot draw terminal confirmation: {error}"))?;
        self.stdout
            .flush()
            .map_err(|error| format!("soda: cannot flush terminal confirmation: {error}"))?;
        loop {
            let event = event::read()
                .map_err(|error| format!("soda: cannot read confirmation: {error}"))?;
            if let Event::Key(key) = event {
                if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                    continue;
                }
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => return Ok(true),
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Enter | KeyCode::Esc => {
                        return Ok(false)
                    }
                    _ => {}
                }
            }
        }
    }
}

pub(super) struct CrosstermControl<'a> {
    stdout: &'a mut Stdout,
}

impl TerminalControl for CrosstermControl<'_> {
    fn enable_raw_mode(&mut self) -> Result<(), String> {
        terminal::enable_raw_mode()
            .map_err(|error| format!("soda: cannot enable terminal raw mode: {error}"))
    }

    fn disable_raw_mode(&mut self) -> Result<(), String> {
        terminal::disable_raw_mode()
            .map_err(|error| format!("soda: cannot disable terminal raw mode: {error}"))
    }

    fn enter_alternate_screen(&mut self) -> Result<(), String> {
        execute!(self.stdout, EnterAlternateScreen)
            .map_err(|error| format!("soda: cannot enter alternate screen: {error}"))
    }

    fn leave_alternate_screen(&mut self) -> Result<(), String> {
        execute!(self.stdout, LeaveAlternateScreen)
            .map_err(|error| format!("soda: cannot leave alternate screen: {error}"))
    }

    fn hide_cursor(&mut self) -> Result<(), String> {
        execute!(self.stdout, Hide)
            .map_err(|error| format!("soda: cannot hide terminal cursor: {error}"))
    }

    fn show_cursor(&mut self) -> Result<(), String> {
        execute!(
            self.stdout,
            ResetColor,
            SetAttribute(Attribute::Reset),
            Show
        )
        .map_err(|error| format!("soda: cannot restore terminal cursor: {error}"))
    }

    fn clear_screen(&mut self) -> Result<(), String> {
        execute!(self.stdout, Clear(ClearType::All))
            .map_err(|error| format!("soda: cannot clear terminal screen: {error}"))
    }
}

impl TerminalLifecycle for CrosstermTerminal {
    fn enter(&mut self) -> Result<(), String> {
        let mut control = CrosstermControl {
            stdout: &mut self.stdout,
        };
        self.session.enter(&mut control)
    }

    fn exit(&mut self) -> Result<(), String> {
        let mut control = CrosstermControl {
            stdout: &mut self.stdout,
        };
        self.session.exit(&mut control)
    }
}

impl Drop for CrosstermTerminal {
    fn drop(&mut self) {
        let _ = self.exit();
    }
}

fn navigation_row_text(row: &ReviewPathTreeFlatRow, selected_id: Option<&str>) -> String {
    match row {
        ReviewPathTreeFlatRow::Dir {
            depth,
            name,
            expanded,
            additions,
            deletions,
            file_count,
            ..
        } => format!(
            "{}{} {}/ ({}){}",
            "  ".repeat(*depth),
            if *expanded { "-" } else { "+" },
            name,
            file_count,
            format_navigation_stats(*additions, *deletions)
        ),
        ReviewPathTreeFlatRow::File {
            depth,
            name,
            entry,
            additions,
            deletions,
            ..
        } => {
            let selected = selected_id == Some(entry.id.as_str());
            let changelist = if entry.cl == "default" {
                String::new()
            } else {
                format!(" [{}]", entry.cl)
            };
            format!(
                "{} {}[{}] {}{}{}",
                if selected { ">" } else { " " },
                "  ".repeat(*depth),
                review_action_badge(&entry.action),
                name,
                changelist,
                format_navigation_stats(*additions, *deletions)
            )
        }
    }
}

fn review_action_badge(action: &str) -> &'static str {
    match action.to_ascii_lowercase().as_str() {
        "add" => "A",
        "delete" => "D",
        "rename" => "R",
        _ => "M",
    }
}

fn format_navigation_stats(additions: f64, deletions: f64) -> String {
    if additions == 0.0 && deletions == 0.0 {
        String::new()
    } else {
        format!(
            " +{}/-{}",
            format_navigation_count(additions),
            format_navigation_count(deletions)
        )
    }
}

fn format_navigation_count(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

fn fit_to_width(value: &str, width: u16) -> String {
    let mut value = truncate_to_width(&sanitize_terminal_text(value), width);
    let remaining = usize::from(width).saturating_sub(value.chars().count());
    value.extend(std::iter::repeat_n(' ', remaining));
    value
}

pub(super) fn truncate_to_width(value: &str, width: u16) -> String {
    value.chars().take(usize::from(width)).collect()
}
