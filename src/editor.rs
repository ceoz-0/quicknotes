use chrono::Local;
use ropey::{Rope, RopeSlice};
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

const GRAPHEME_LOOKBACK: usize = 256;

#[derive(Debug)]
pub struct EditorState {
    text: Rope,
    cursor_char: usize,
    preferred_col: Option<usize>,
    render_cache: Option<Rc<String>>,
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

impl Default for EditorState {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            text: Rope::new(),
            cursor_char: 0,
            preferred_col: None,
            render_cache: None,
            render_generation: 0,
            content_dirty: false,
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.text.insert(self.cursor_char, text);
        self.cursor_char += text.chars().count();
        self.preferred_col = None;
        self.mark_text_dirty();
    }

    pub fn insert_newline(&mut self) {
        self.insert_text("\n");
    }

    pub fn delete_backward(&mut self) {
        if self.cursor_char == 0 {
            return;
        }
        let start = self.prev_grapheme_boundary(self.cursor_char);
        self.text.remove(start..self.cursor_char);
        self.cursor_char = start;
        self.preferred_col = None;
        self.mark_text_dirty();
    }

    pub fn delete_forward(&mut self) {
        if self.cursor_char >= self.text.len_chars() {
            return;
        }
        let end = self.next_grapheme_boundary(self.cursor_char);
        self.text.remove(self.cursor_char..end);
        self.preferred_col = None;
        self.mark_text_dirty();
    }

    pub fn move_left(&mut self) {
        if self.cursor_char == 0 {
            return;
        }
        self.cursor_char = self.prev_grapheme_boundary(self.cursor_char);
        self.preferred_col = None;
    }

    pub fn move_right(&mut self) {
        if self.cursor_char >= self.text.len_chars() {
            return;
        }
        self.cursor_char = self.next_grapheme_boundary(self.cursor_char);
        self.preferred_col = None;
    }

    pub fn move_up(&mut self) {
        let (line_idx, col) = self.cursor_line_col();
        if line_idx == 0 {
            self.cursor_char = 0;
            self.preferred_col = Some(col);
            return;
        }
        let target_col = self.preferred_col.unwrap_or(col);
        self.move_to_line_col(line_idx - 1, target_col);
        self.preferred_col = Some(target_col);
    }

    pub fn move_down(&mut self) {
        let (line_idx, col) = self.cursor_line_col();
        let total_lines = self.text.len_lines();
        if line_idx + 1 >= total_lines {
            return;
        }
        let target_col = self.preferred_col.unwrap_or(col);
        self.move_to_line_col(line_idx + 1, target_col);
        self.preferred_col = Some(target_col);
    }

    pub fn move_line_start(&mut self) {
        let line_idx = self
            .text
            .char_to_line(self.cursor_char.min(self.text.len_chars()));
        self.cursor_char = self.text.line_to_char(line_idx);
        self.preferred_col = None;
    }

    pub fn move_line_end(&mut self) {
        let line_idx = self
            .text
            .char_to_line(self.cursor_char.min(self.text.len_chars()));
        let line_slice = self.text.line(line_idx);
        let line_len = line_content_len(line_slice);
        self.cursor_char = self.text.line_to_char(line_idx) + line_len;
        self.preferred_col = None;
    }

    pub fn set_cursor_from_byte(&mut self, byte_idx: usize) {
        let clamped_byte = byte_idx.min(self.text.len_bytes());
        self.cursor_char = self.text.byte_to_char(clamped_byte);
        self.preferred_col = None;
    }

    pub fn cursor_byte_index(&self) -> usize {
        self.text
            .char_to_byte(self.cursor_char.min(self.text.len_chars()))
    }

    pub fn render_text(&mut self) -> Rc<String> {
        if self.render_cache.is_none() {
            let snapshot = Rc::new(self.text.to_string());
            self.render_cache = Some(snapshot);
        }
        self.render_cache
            .as_ref()
            .expect("render cache must exist")
            .clone()
    }

    pub fn render_generation(&self) -> u64 {
        self.render_generation
    }

    pub fn document_stats(&self) -> DocumentStats {
        let mut words = 0usize;
        for chunk in self.text.chunks() {
            words += chunk.split_whitespace().count();
        }
        DocumentStats {
            lines: self.text.len_lines().max(1),
            words,
            characters: self.text.len_chars(),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.content_dirty
    }

    pub fn mark_clean(&mut self) {
        self.content_dirty = false;
    }

    pub fn text_snapshot(&self) -> Rope {
        self.text.clone()
    }

    pub fn set_text(&mut self, content: &str) {
        self.text = Rope::from_str(content);
        self.cursor_char = 0;
        self.preferred_col = None;
        self.render_cache = None;
        self.render_generation = self.render_generation.wrapping_add(1);
        self.content_dirty = false;
    }

    pub fn replace_range_bytes(&mut self, start_byte: usize, end_byte: usize, replacement: &str) {
        let bounded_start = start_byte.min(self.text.len_bytes());
        let bounded_end = end_byte.min(self.text.len_bytes());
        if bounded_start >= bounded_end {
            return;
        }
        let start_char = self.text.byte_to_char(bounded_start);
        let end_char = self.text.byte_to_char(bounded_end);
        self.text.remove(start_char..end_char);
        self.text.insert(self.text.byte_to_char(bounded_start), replacement);
        self.cursor_char = self.text.byte_to_char(bounded_start + replacement.len());
        self.preferred_col = None;
        self.mark_text_dirty();
    }

    fn prev_grapheme_boundary(&self, pos: usize) -> usize {
        if pos == 0 {
            return 0;
        }
        let start = pos.saturating_sub(GRAPHEME_LOOKBACK);
        let slice = self.text.slice(start..pos);
        let slice_str = slice.to_string();
        let mut current = start;
        for grapheme in slice_str.graphemes(true) {
            let grapheme_len = grapheme.chars().count();
            if current + grapheme_len >= pos {
                return current;
            }
            current += grapheme_len;
        }
        start
    }

    fn next_grapheme_boundary(&self, pos: usize) -> usize {
        let total = self.text.len_chars();
        if pos >= total {
            return total;
        }
        let end = (pos + GRAPHEME_LOOKBACK).min(total);
        let slice = self.text.slice(pos..end);
        let slice_str = slice.to_string();
        if let Some(grapheme) = slice_str.graphemes(true).next() {
            let grapheme_len = grapheme.chars().count();
            return (pos + grapheme_len).min(total);
        }
        total
    }

    fn cursor_line_col(&self) -> (usize, usize) {
        let clamped = self.cursor_char.min(self.text.len_chars());
        let line_idx = self.text.char_to_line(clamped);
        let line_start = self.text.line_to_char(line_idx);
        (line_idx, clamped - line_start)
    }

    fn move_to_line_col(&mut self, line_idx: usize, target_col: usize) {
        let safe_line = line_idx.min(self.text.len_lines().saturating_sub(1));
        let line_slice = self.text.line(safe_line);
        let line_len = line_content_len(line_slice);
        let clamped_col = target_col.min(line_len);
        self.cursor_char = self.text.line_to_char(safe_line) + clamped_col;
    }

    fn mark_text_dirty(&mut self) {
        self.render_cache = None;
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

pub fn save_note_to_disk(title: &str, content: Rope) -> Result<PathBuf, std::io::Error> {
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
    writeln!(file, "# {}", safe_title)?;
    writeln!(file)?;

    let needs_trailing_newline = match content.len_chars() {
        0 => true,
        len => content.char(len - 1) != '\n',
    };

    content.write_to(&mut file)?;
    if needs_trailing_newline {
        writeln!(file)?;
    } else {
        file.flush()?;
    }

    Ok(file_path)
}

fn line_content_len(line: RopeSlice) -> usize {
    let mut len = line.len_chars();
    if len > 0 && line.char(len - 1) == '\n' {
        len -= 1;
    }
    len
}

pub type SharedEditor = RefCell<EditorState>;

#[derive(Clone, Copy, Debug, Default)]
pub struct DocumentStats {
    pub lines: usize,
    pub words: usize,
    pub characters: usize,
}
