use chrono::Local;
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug)]
pub struct EditorState {
    lines: Vec<String>,
    cursor_line: usize,
    cursor_col: usize,
    preferred_col: Option<usize>,
    render_cache: String,
    render_dirty: bool,
    render_generation: u64,
    content_dirty: bool,
}

#[derive(Clone, Copy)]
pub enum EditorCommand {
    InsertNewline,
    DeleteBackward,
    DeleteForward,
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    MoveLineStart,
    MoveLineEnd,
    InsertTab,
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            cursor_line: 0,
            cursor_col: 0,
            preferred_col: None,
            render_cache: String::new(),
            render_dirty: true,
            render_generation: 0,
            content_dirty: false,
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        for grapheme in text.graphemes(true) {
            if grapheme == "\n" {
                self.insert_newline();
            } else {
                self.insert_grapheme(grapheme);
            }
        }
    }

    pub fn insert_newline(&mut self) {
        let line = self
            .lines
            .get_mut(self.cursor_line)
            .expect("editor line missing during newline");
        let byte_idx = byte_index_for_grapheme(line, self.cursor_col);
        let tail = line.split_off(byte_idx);
        self.lines.insert(self.cursor_line + 1, tail);
        self.cursor_line += 1;
        self.cursor_col = 0;
        self.mark_text_dirty();
        self.preferred_col = None;
    }

    pub fn delete_backward(&mut self) {
        if self.cursor_col > 0 {
            let line = &mut self.lines[self.cursor_line];
            let end = byte_index_for_grapheme(line, self.cursor_col);
            let start = byte_index_for_grapheme(line, self.cursor_col - 1);
            line.drain(start..end);
            self.cursor_col -= 1;
            self.mark_text_dirty();
        } else if self.cursor_line > 0 {
            let tail = self.lines.remove(self.cursor_line);
            self.cursor_line -= 1;
            let line = &mut self.lines[self.cursor_line];
            let line_len = grapheme_count(line);
            line.push_str(&tail);
            self.cursor_col = line_len;
            self.mark_text_dirty();
        }
        self.preferred_col = None;
        self.ensure_line_present();
    }

    pub fn delete_forward(&mut self) {
        let line_len = grapheme_count(&self.lines[self.cursor_line]);
        if self.cursor_col < line_len {
            let line = &mut self.lines[self.cursor_line];
            let start = byte_index_for_grapheme(line, self.cursor_col);
            let end = byte_index_for_grapheme(line, self.cursor_col + 1);
            line.drain(start..end);
            self.mark_text_dirty();
        } else if self.cursor_line + 1 < self.lines.len() {
            let next_line = self.lines.remove(self.cursor_line + 1);
            self.lines[self.cursor_line].push_str(&next_line);
            self.mark_text_dirty();
        }
        self.preferred_col = None;
        self.ensure_line_present();
    }

    pub fn move_left(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = grapheme_count(&self.lines[self.cursor_line]);
        }
        self.preferred_col = None;
    }

    pub fn move_right(&mut self) {
        let line_len = grapheme_count(&self.lines[self.cursor_line]);
        if self.cursor_col < line_len {
            self.cursor_col += 1;
        } else if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = 0;
        }
        self.preferred_col = None;
    }

    pub fn move_up(&mut self) {
        if self.cursor_line == 0 {
            return;
        }
        let target_col = self.preferred_col.unwrap_or(self.cursor_col);
        self.cursor_line -= 1;
        let line_len = grapheme_count(&self.lines[self.cursor_line]);
        self.cursor_col = target_col.min(line_len);
        self.preferred_col = Some(target_col);
    }

    pub fn move_down(&mut self) {
        if self.cursor_line + 1 >= self.lines.len() {
            return;
        }
        let target_col = self.preferred_col.unwrap_or(self.cursor_col);
        self.cursor_line += 1;
        let line_len = grapheme_count(&self.lines[self.cursor_line]);
        self.cursor_col = target_col.min(line_len);
        self.preferred_col = Some(target_col);
    }

    pub fn move_line_start(&mut self) {
        self.cursor_col = 0;
        self.preferred_col = None;
    }

    pub fn move_line_end(&mut self) {
        self.cursor_col = grapheme_count(&self.lines[self.cursor_line]);
        self.preferred_col = None;
    }

    pub fn text_for_render(&mut self) -> &str {
        if self.render_dirty {
            self.render_cache.clear();
            for (idx, line) in self.lines.iter().enumerate() {
                if idx > 0 {
                    self.render_cache.push('\n');
                }
                self.render_cache.push_str(line);
            }
            self.render_dirty = false;
        }
        &self.render_cache
    }

    pub fn text_snapshot(&self) -> String {
        let mut out = String::new();
        for (idx, line) in self.lines.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            out.push_str(line);
        }
        out
    }

    pub fn cursor_byte_index(&self) -> usize {
        let mut total = 0;
        for (idx, line) in self.lines.iter().enumerate() {
            if idx == self.cursor_line {
                total += byte_index_for_grapheme(line, self.cursor_col);
                break;
            }
            total += line.len();
            if idx + 1 < self.lines.len() {
                total += 1;
            }
        }
        total
    }

    pub fn document_stats(&self) -> DocumentStats {
        let lines = self.lines.len().max(1);
        let mut characters = 0usize;
        let mut words = 0usize;
        for line in &self.lines {
            characters += grapheme_count(line);
            words += line.split_whitespace().count();
        }

        DocumentStats {
            lines,
            words,
            characters,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.content_dirty
    }

    pub fn mark_clean(&mut self) {
        self.content_dirty = false;
    }

    pub fn set_cursor_from_byte(&mut self, byte_idx: usize) {
        let mut remaining = byte_idx;
        for (idx, line) in self.lines.iter().enumerate() {
            let line_bytes = line.len();
            if remaining <= line_bytes {
                self.cursor_line = idx;
                self.cursor_col = grapheme_index_at_byte(line, remaining);
                self.preferred_col = None;
                return;
            }
            remaining = remaining.saturating_sub(line_bytes);
            if idx + 1 < self.lines.len() {
                if remaining == 0 {
                    self.cursor_line = idx + 1;
                    self.cursor_col = 0;
                    self.preferred_col = None;
                    return;
                }
                remaining = remaining.saturating_sub(1);
            }
        }
        if let Some(last) = self.lines.len().checked_sub(1) {
            self.cursor_line = last;
            self.cursor_col = grapheme_count(&self.lines[last]);
            self.preferred_col = None;
        }
    }

    pub fn render_generation(&self) -> u64 {
        self.render_generation
    }

    fn insert_grapheme(&mut self, grapheme: &str) {
        let line = self
            .lines
            .get_mut(self.cursor_line)
            .expect("editor line missing during insert");
        let byte_idx = byte_index_for_grapheme(line, self.cursor_col);
        line.insert_str(byte_idx, grapheme);
        self.cursor_col += 1;
        self.mark_text_dirty();
        self.preferred_col = None;
    }

    fn ensure_line_present(&mut self) {
        if self.lines.is_empty() {
            self.lines.push(String::new());
            self.cursor_line = 0;
            self.cursor_col = 0;
        }
    }

    fn mark_text_dirty(&mut self) {
        self.render_dirty = true;
        self.render_generation = self.render_generation.wrapping_add(1);
        self.content_dirty = true;
    }
}

pub fn apply_editor_command(state: &mut EditorState, command: EditorCommand) {
    match command {
        EditorCommand::InsertNewline => state.insert_newline(),
        EditorCommand::DeleteBackward => state.delete_backward(),
        EditorCommand::DeleteForward => state.delete_forward(),
        EditorCommand::MoveLeft => state.move_left(),
        EditorCommand::MoveRight => state.move_right(),
        EditorCommand::MoveUp => state.move_up(),
        EditorCommand::MoveDown => state.move_down(),
        EditorCommand::MoveLineStart => state.move_line_start(),
        EditorCommand::MoveLineEnd => state.move_line_end(),
        EditorCommand::InsertTab => state.insert_text("    "),
    }
}

pub fn save_note_to_disk(title: &str, content: &str) -> Result<PathBuf, std::io::Error> {
    let safe_title = if title.is_empty() {
        "untitled".to_string()
    } else {
        title.to_string()
    };
    let slug: String = safe_title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();

    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let note_dir = PathBuf::from(home).join("Notes");
    fs::create_dir_all(&note_dir)?;

    let now = Local::now();
    let filename = format!("{}_{}.txt", now.format("%Y-%m-%d_%H-%M"), slug);
    let file_path = note_dir.join(filename);
    let mut file = File::create(&file_path)?;
    writeln!(file, "# {}\n\n{}", safe_title, content)?;
    Ok(file_path)
}

fn grapheme_count(line: &str) -> usize {
    line.graphemes(true).count()
}

fn byte_index_for_grapheme(line: &str, col: usize) -> usize {
    if col == 0 {
        return 0;
    }
    line.grapheme_indices(true)
        .nth(col)
        .map(|(idx, _)| idx)
        .unwrap_or_else(|| line.len())
}

fn grapheme_index_at_byte(line: &str, byte_idx: usize) -> usize {
    line.grapheme_indices(true)
        .take_while(|(idx, _)| *idx < byte_idx)
        .count()
}

pub type SharedEditor = RefCell<EditorState>;

#[derive(Clone, Copy, Debug, Default)]
pub struct DocumentStats {
    pub lines: usize,
    pub words: usize,
    pub characters: usize,
}
