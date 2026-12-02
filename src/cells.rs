use std::rc::Rc;

use crate::{
    csv_io::int_to_base_26,
    cmd_err::CmdErr,
    history::History,
    terminal::WinInfo,
};

#[derive(Clone, Debug)]
pub struct EscSeq {
    pub seq: String,
    pub start: usize,
    pub len: usize,
}

impl EscSeq {
    pub fn new() -> Self {
        Self {
            seq: String::new(),
            start: 0usize,
            len: 0usize,
        }
    }

    pub fn clone(&self) -> Self {
        Self {
            seq: self.seq.clone(),
            start: self.start,
            len: self.len,
        }
    }

    pub fn push_seq(&mut self, c: char) {
        self.seq.push(c);
        self.len = self.seq.len();
    }

    pub fn set_start(&mut self, c: char, i: usize) {
        self.push_seq(c);
        self.start = i;
    }
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub content: String,
    pub escape_sequences: Vec<EscSeq>,
    pub width: usize,
    pub text_offset: usize,
    pub is_focused: bool,
}

impl Cell {
    pub fn new(content: &str) -> Self {
        // store escapes and their indices
        let mut esq = Vec::<EscSeq>::new();

        let mut line = String::new();
        let mut e = EscSeq::new();
        
        let mut x = false;
        let mut is_csi = false;
        let mut i = 0usize;
        // check for escape sequences;
        for c in content.chars() {
            match c {
                '\x1b' => {
                    x = true;
                    e.set_start(c, i);
                    continue;
                }
                '[' if x => {
                    is_csi = true;
                    e.push_seq(c);
                    continue;
                }
                '@'..='~' if x => {
                    e.push_seq(c);
                    esq.push(e.clone());
                    e = EscSeq::new();

                    x = false;
                    is_csi = false;
                    continue;
                }
                '\n' => {
                    let mut nl = EscSeq::new();
                    nl.set_start(c, i);
                    esq.push(nl);
                    continue;
                }
                _ => {
                    match x {
                        false => {
                            line.push(c);
                            i += 1;
                        }
                        true => {
                            e.push_seq(c);
                            match is_csi {
                                true => continue,
                                false => {
                                    esq.push(e.clone());
                                    e = EscSeq::new();

                                    x = false;
                                }
                            }
                        }
                    }
                }
            }
        }

        Self { 
            content: line,
            escape_sequences: esq,
            width: 12usize,
            text_offset: 0usize,
            is_focused: false,
        }
    }

    fn clone_escapes(&self) -> Vec<EscSeq> {
        let mut copy = Vec::<EscSeq>::new();
        for esc in &self.escape_sequences {
            copy.push(esc.clone());
        }

        copy
    }

    pub fn view(&self) -> &str {
        &self.content[..]
    }

    pub fn raw_content(&self) -> String {
        let mut raw = String::new();
        let mut escapes = self.escape_sequences.clone();
        escapes.sort_by_key(|esc| esc.start);

        let mut escape_idx = 0usize;
        for (content_idx, c) in self.content.chars().enumerate() {
            while escape_idx < escapes.len() && escapes[escape_idx].start == content_idx {
                raw.push_str(&escapes[escape_idx].seq);
                escape_idx += 1;
            }
            raw.push(c);
        }

        while escape_idx < escapes.len() {
            raw.push_str(&escapes[escape_idx].seq);
            escape_idx += 1;
        }

        raw
    }

    pub fn clone(&self) -> Self {
        Self { 
            content: self.content.clone(),
            escape_sequences: self.clone_escapes(),
            width: self.width,
            text_offset: self.text_offset,
            is_focused: self.is_focused,
        } 
    }

    pub fn len(&self) -> usize {
        self.content.chars().count()
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.is_focused = focused;
    }

    // directly set it; width is the column's, since the cell's own
    // can predate a resize
    pub fn set_text_offset(&mut self, val: usize, width: usize) {
        self.text_offset = val.min(self.len().saturating_sub(width));
    }

    pub fn set_width(&mut self, w: usize) {
        self.width = w;
    }
}

#[cfg(test)]
mod tests {
    use super::Cell;

    #[test]
    fn cell_new_stores_newline_as_hidden_escape() {
        let cell = Cell::new("a\nb");

        assert_eq!(cell.content, "ab");
        assert_eq!(cell.escape_sequences.len(), 1);
        assert_eq!(cell.escape_sequences[0].seq, "\n");
        assert_eq!(cell.escape_sequences[0].start, 1);
        assert_eq!(cell.escape_sequences[0].len, 1);
    }

    #[test]
    fn raw_content_reinserts_hidden_escapes() {
        let cell = Cell::new("a\nb\x1b[31mc");

        assert_eq!(cell.content, "abc");
        assert_eq!(cell.raw_content(), "a\nb\x1b[31mc");
    }
}

#[derive(Debug)]
pub struct Column {
    // shared with undo snapshots at two levels: a snapshot shares the whole
    // column, the first edit after it copies the list of cell pointers
    // (cells_mut) and editing a cell copies just that cell (Rc::make_mut).
    // read through `cells`, write through cells_mut / get_cell
    pub cells: Rc<Vec<Rc<Cell>>>,
    pub start: usize, // terminal col where this begins
    pub width: usize,
    pub indices: Vec<usize>,
    pub padding: usize,
}

impl Column {
    pub fn new() -> Self {
        let cells = Rc::new(Vec::<Rc<Cell>>::with_capacity(256));
        let indices = Vec::<usize>::with_capacity(256);
        Self {
            cells,
            start: 0usize,
            width: 12usize,
            indices,
            padding: 0usize,
        }
    }

    // a copy of the column with nothing focused
    pub fn clone(&self) -> Self {
        let mut col = self.share();
        col.clear_focus();
        col
    }

    // a copy that shares the cells until either side edits them
    pub fn share(&self) -> Self {
        Self {
            cells: Rc::clone(&self.cells),
            start: self.start,
            width: self.width,
            indices: self.indices.clone(),
            padding: self.padding,
        }
    }

    pub fn cells_mut(&mut self) -> &mut Vec<Rc<Cell>> {
        Rc::make_mut(&mut self.cells)
    }

    // unfocus every focused cell, only copying the column if one is
    pub fn clear_focus(&mut self) {
        let focused: Vec<usize> = self.cells
            .iter()
            .enumerate()
            .filter(|(_, cell)| cell.is_focused)
            .map(|(i, _)| i)
            .collect();
        if focused.is_empty() {
            return;
        }
        let cells = self.cells_mut();
        for i in focused {
            Rc::make_mut(&mut cells[i]).is_focused = false;
        }
    }

    pub fn push_cell(&mut self, cell: Cell) {
        if self.padding > 0 {
            // add it as the last shown row, ahead of the padding
            let at = self.len().saturating_sub(self.padding);
            self.insert_new_cells(at, vec![cell]);
            return;
        }
        self.cells_mut().push(Rc::new(cell));
        self.indices.push(self.indices.len());
    }

    pub fn insert_cell(&mut self, idx: usize, cell: Cell) {
        if idx < self.indices.len() {
            let real_idx = self.indices[idx];
            self.cells_mut().insert(real_idx, Rc::new(cell));
            self.indices.push(0usize);
            for i in ((idx + 1)..self.indices.len()).rev() {
                self.indices[i] = self.indices[i - (i > idx) as usize];
                self.indices[i] += (self.indices[i] >= real_idx) as usize;
            }
            for i in 0..idx {
                self.indices[i] += (self.indices[i] >= real_idx) as usize;
            }
        } else {
            self.cells_mut().push(Rc::new(cell));
            self.indices.insert(idx, self.indices.len());
        }
    }

    // insert new cells at display row idx;
    // they go before any padding, which revert() expects at the end
    pub fn insert_new_cells(&mut self, idx: usize, new_cells: Vec<Cell>) {
        let count = new_cells.len();
        let pos = self.cells.len() - self.padding;
        self.cells_mut().splice(pos..pos, new_cells.into_iter().map(Rc::new));
        for real in &mut self.indices {
            if *real >= pos {
                *real += count;
            }
        }
        let idx = idx.min(self.indices.len());
        self.indices.splice(idx..idx, pos..pos + count);
    }

    pub fn remove_cell(&mut self, idx: usize) -> Cell {
        let real_idx = self.indices[idx];
        let cell = Rc::unwrap_or_clone(self.cells_mut().remove(real_idx));

        for i in 0..idx {
            if self.indices[i] > real_idx {
                self.indices[i] -= 1;
            }
        }

        for i in idx + 1..self.indices.len() {
            let shifted = self.indices[i];
            self.indices[i - 1] = if shifted > real_idx {
                shifted - 1
            } else {
                shifted
            };
        }

        self.indices.pop();
        cell
    }

    pub fn reindex(&mut self) {
        // already in display order: leave the cells shared
        if self.padding == 0
        && self.indices.len() == self.cells.len()
        && self.indices.iter().enumerate().all(|(i, &real)| i == real) {
            return;
        }
        let mut reindexed = Vec::<Rc<Cell>>::with_capacity(self.cells.len());
        // padding blanks sit at the end of cells;
        // keep every real cell (shown or hidden) in display order
        let real_len = self.len();
        for &real_idx in &self.indices {
            if real_idx < real_len {
                reindexed.push(Rc::clone(&self.cells[real_idx]));
            }
        }
        self.cells = Rc::new(reindexed);
        self.indices = (0..self.cells.len()).collect();
        self.padding = 0;
    }

    // copies of the rows shown at display rows st..=end,
    // blank where the column shows padding
    pub fn copy_shown(&self, st: usize, end: usize) -> Vec<Rc<Cell>> {
        if st >= self.indices.len() {
            return Vec::<Rc<Cell>>::new();
        }
        let end = end.min(self.indices.len() - 1);
        self.indices[st..=end]
            .iter()
            .map(|&real| {
                let mut cell = Rc::clone(&self.cells[real]);
                if cell.is_focused {
                    Rc::make_mut(&mut cell).is_focused = false;
                }
                cell
            })
            .collect()
    }

    // remove display rows st..=end out of the `shown` rows on screen;
    // rows hidden by a filter/sift/unique stay hidden
    pub fn remove_shown(&mut self, st: usize, end: usize, shown: usize) {
        let shown = shown.min(self.indices.len());
        if st >= shown {
            return;
        }
        let end = end.min(shown - 1);
        let real_len = self.len();

        // padding blanks pair up with hidden rows, so keep them,
        // just out of view; real cells in the range are dropped
        let mut removed = vec![false; self.cells.len()];
        let mut pads = Vec::<usize>::new();
        for &real in &self.indices[st..=end] {
            if real < real_len {
                removed[real] = true;
            } else {
                pads.push(real);
            }
        }

        let mut new_pos = vec![0usize; self.cells.len()];
        let mut kept = 0usize;
        for (real, &gone) in removed.iter().enumerate() {
            new_pos[real] = kept;
            kept += !gone as usize;
        }

        let order = self.indices[..st]
            .iter()
            .chain(&self.indices[end + 1..shown])
            .chain(&pads)
            .chain(&self.indices[shown..]);
        self.indices = order.map(|&real| new_pos[real]).collect();

        let mut real = 0usize;
        self.cells_mut().retain(|_| {
            real += 1;
            !removed[real - 1]
        });
    }

    pub fn swap_cells(&mut self, a: usize, b: usize) {
        let int = self.indices[a];
        self.indices[a] = self.indices[b];
        self.indices[b] = int;
    }

    pub fn bubble_up(&mut self, start: usize, end: usize) {
        for i in start..end {
            self.swap_cells(i, i + 1);
        }
    }

    pub fn bubble_down(&mut self, start: usize, end: usize) {
        for i in (end + 1..=start).rev() {
            self.swap_cells(i, i - 1);
        }
    }

    pub fn make_unique(&mut self) -> usize {
        // only rows currently shown take part;
        // rows hidden by an earlier filter/unique stay hidden
        let visible = self.visible_len();
        let mut seen = Vec::<&str>::new();
        let mut seen_idx = Vec::<usize>::new();
        let mut u_idx = Vec::<usize>::new();
        for i in 0..visible {
            let cur = self.indices[i];
            let content = &self.cells[cur].content;
            if content == "" || seen.contains(&content.as_str()) {
                seen_idx.push(cur);
            } else {
                seen.push(content);
                u_idx.push(cur);
            }
        }
        // save num unique to return
        let uq_len = u_idx.len();
        if !seen_idx.is_empty() {
            let seen_len = seen_idx.len();
            self.padding += seen_len;
            
            for _ in 0..seen_len {
                u_idx.push(self.cells.len());
                self.cells_mut().push(Rc::new(Cell::new("")));
            }
            u_idx.append(&mut seen_idx);
            u_idx.extend_from_slice(&self.indices[visible..]);
            
            self.indices = u_idx;
        }

        uq_len
    }

    pub fn revert(&mut self) {
        self.indices = (0..self.len()).collect();
        if self.padding > 0 {
            let len = self.cells.len() - self.padding;
            self.cells_mut().truncate(len);
        }
        self.padding = 0;
    }

    pub fn set_start(&mut self, st: usize) {
        self.start = st;
    }

    pub fn set_width(&mut self, w: usize) {
        self.width = w;
        if self.cells.iter().all(|cell| cell.width == w) {
            return;
        }
        for cell in self.cells_mut() {
            if cell.width != w {
                Rc::make_mut(cell).width = w;
            }
        }
    }

    pub fn col_width(&self) -> usize {
        return self.width + 3 // + 3 for formatting
    }

    pub fn view_cell(&self, idx: usize) -> &str {
        let real_idx = self.indices[idx];
        self.cells.get(real_idx).unwrap().view()
    }

    pub fn cell(&self, idx: usize) -> &Cell {
        &self.cells[self.indices[idx]]
    }

    // copies the cell first if an undo snapshot shares it
    pub fn get_cell(&mut self, idx: usize) -> &mut Cell {
        let real_idx = self.indices[idx];
        Rc::make_mut(self.cells_mut().get_mut(real_idx).unwrap())
    }

    pub fn len(&self) -> usize {
        self.cells.len() - self.padding
    }

    // rows currently shown; filters, sifts and uniques hide the rest
    pub fn visible_len(&self) -> usize {
        self.len().saturating_sub(self.padding).min(self.indices.len())
    }
}

#[derive(Debug)]
pub struct Cells {
    pub filename: String,
    pub delim: char,
    pub header: Vec<Cell>,
    pub col_ids: Vec<Cell>,
    pub columns: Vec<Column>,
    pub w_cell: (usize, usize),
    pub changed: bool,
    pub written: bool,
    pub slices: usize,
    // rows end in \r\n (kept so a CRLF file is written back as CRLF)
    pub crlf: bool,
}

impl Cells {
    pub fn new(filename: String, delim: char, header: Vec<Cell>, col_ids: Vec<Cell>, num_cols: usize) -> Self {
        let columns = Vec::<Column>::with_capacity(num_cols);
        let w_cell = (0usize, 0usize);
        let changed = false;
        let written = false;
        let slices = 0usize;

        Self { 
            filename,
            delim,
            header, 
            col_ids, 
            columns, 
            w_cell, 
            changed, 
            written,
            slices,
            crlf: false,
        }
    }

    pub fn clone(&self) -> Self {
        Self {
            filename: self.filename.clone(),
            delim: self.delim,
            header: Self::clone_cell_row(&self.header),
            col_ids: Self::clone_cell_row(&self.col_ids),
            // shared, not copied: this is what makes undo snapshots cheap.
            // the focused cell stays focused in the copy; clear_focus it
            // before showing the copy
            columns: self.columns.iter().map(|col| col.share()).collect(),
            w_cell: self.w_cell,
            changed: self.changed,
            written: self.written,
            slices: self.slices,
            crlf: self.crlf,
        }
    }

    pub fn clear_focus(&mut self) {
        for col in &mut self.columns {
            col.clear_focus();
        }
    }

    pub fn clone_cell_row(row: &Vec<Cell>) -> Vec<Cell> {
        let mut new_row = Vec::<Cell>::new();
        for cell in row {
            new_row.push(cell.clone());
        }

        new_row
    }

    pub fn set_column_width(&mut self, w: usize) {
        let width = w.max(3);
        let idx = self.w_cell.0; // w_cell is where the focus is
        let column = self.columns.get_mut(idx).unwrap();
        let col_id = self.col_ids.get_mut(idx).unwrap();
        let col_name = self.header.get_mut(idx).unwrap();
        column.set_width(width);
        col_id.set_width(width);
        col_name.set_width(width);
        self.changed = true;
    }

    pub fn set_w_cell(&mut self, col: usize, row: usize) {
        // only write cells whose flag changes, so a redraw doesn't copy
        // a column it shares with an undo snapshot
        let prev_focused = self.columns.get(self.w_cell.0)
            .and_then(|c| c.indices.get(self.w_cell.1).and_then(|&r| c.cells.get(r)))
            .is_some_and(|cell| cell.is_focused);
        if prev_focused && self.w_cell == (col, row) {
            return;
        }
        // first unfocus the previous w_cell,
        // which may no longer exist if the sheet shrank
        if prev_focused {
            if let Some(prev) = self.try_w_cell() {
                prev.set_focused(false);
            }
        }
        self.w_cell = (col, row);
        self.w_cell().set_focused(true);
    }

    fn try_w_cell(&mut self) -> Option<&mut Cell> {
        let (col, row) = self.w_cell;
        let column = self.columns.get_mut(col)?;
        let real_idx = *column.indices.get(row)?;
        if real_idx >= column.cells.len() {
            return None;
        }
        Some(Rc::make_mut(&mut column.cells_mut()[real_idx]))
    }

    pub fn push_column(&mut self, col: Column) {
        self.columns.push(col);
    }

    pub fn insert_column(&mut self, idx: usize, col: Column) {
        self.columns.insert(idx, col);
    }

    pub fn insert_col_name(&mut self, idx: usize, col_name: Cell) {
        self.header.insert(idx, col_name);
    }

    pub fn push_to_col(&mut self, col: usize, cell: Cell) {
        self.columns[col].push_cell(cell);
    }

    pub fn get_column(&mut self, idx: usize) -> &mut Column {
        self.columns.get_mut(idx).unwrap()
    }

    pub fn num_cols(&self) -> usize {
        self.columns.len()
    }

    pub fn num_rows(&self) -> usize {
        self.columns[0].len()
    }

    // rows currently shown; filters, sifts and uniques hide the rest.
    // column-only ops (col u, col f -f) shorten just one column,
    // so the sheet shows as many rows as its longest column
    pub fn visible_rows(&self) -> usize {
        self.columns.iter().map(|col| col.visible_len()).max().unwrap_or(0)
    }

    pub fn w_cell(&mut self) -> &mut Cell {
        let col = self.columns.get_mut(self.w_cell.0).unwrap();
        col.get_cell(self.w_cell.1)
    }

    pub fn increment_col_ids(&mut self) {
        let len = self.col_ids.len() as u32; 
        self.col_ids.push(Cell::new(&int_to_base_26(len)));
    }

    pub fn get_col_idx<'a>(&self, id: &'a str) -> Result<usize, CmdErr<'a>> {
        let first = match id.chars().next() {
            Some(c) => c,
            None => return Err(CmdErr::NoId(id)),
        };
        if first == '\'' || first == '"' {
            let inner = &id[first.len_utf8()..];
            let name = inner.strip_suffix(first).unwrap_or(inner);
            for i in 0..self.header.len() {
                if self.header[i].content == name {
                    return Ok(i);
                }
            }
            return Err(CmdErr::NoName(id));
        } else {
            for i in 0..self.col_ids.len() {
                if &self.col_ids[i].content == id {
                    return Ok(i);
                }
            }
            return Err(CmdErr::NoId(id));
        }
    }
}

pub struct Context {
    pub id: usize,
    pub cells: Cells,
    pub w_pointer: usize,
    pub h_pointer: usize,
    pub w_offset: usize,
    pub h_offset: usize,
}

impl Context {
    pub fn new(id: usize, cells: Cells) -> Self {
        Self {
            id,
            cells,
            w_pointer: 0usize,
            h_pointer: 0usize,
            w_offset: 0usize,
            h_offset: 0usize,
        }
    }

    pub fn save(&mut self, wi: &WinInfo) {
        self.w_pointer = wi.w_pointer;
        self.h_pointer = wi.h_pointer;
        self.w_offset = wi.w_offset;
        self.h_offset = wi.h_offset;
    }

    pub fn cells(&mut self) -> &mut Cells {
        &mut self.cells
    }

    pub fn clone(&self) -> Self {
        Self {
            id: self.id,
            cells: self.cells.clone(),
            w_pointer: self.w_pointer,
            h_pointer: self.h_pointer,
            w_offset: self.w_offset,
            h_offset: self.h_offset,
        }
    }

    // exchange everything but the id with another context
    pub fn swap_state(&mut self, other: &mut Context) {
        std::mem::swap(&mut self.cells, &mut other.cells);
        std::mem::swap(&mut self.w_pointer, &mut other.w_pointer);
        std::mem::swap(&mut self.h_pointer, &mut other.h_pointer);
        std::mem::swap(&mut self.w_offset, &mut other.w_offset);
        std::mem::swap(&mut self.h_offset, &mut other.h_offset);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SplitDirection {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SplitPane {
    First,
    Second,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitView {
    pub direction: SplitDirection,
    pub first: usize,
    pub second: usize,
    pub active: SplitPane,
}

pub struct Csvs {
    pub contexts: Vec<Context>,
    pub handle: usize,
    pub history: History,
    // set when a command swaps out a sheet without changing the sheet count
    // (`sh open -i`), so the change still lands in the history
    pub replaced: bool,
    // the sheet that was focused before this one (for backtick)
    pub prev: Option<usize>,
    pub split: Option<SplitView>,
}

impl Csvs {
    pub fn new(contexts: Vec<Context>) -> Self {
        Self {
            contexts,
            handle: 0usize,
            history: History::new(),
            replaced: false,
            prev: None,
            split: None,
        }
    }

    pub fn push_context(&mut self, con: Context) {
        self.contexts.push(con);
    }
    
    pub fn save_context(&mut self, wi: &WinInfo) {
        self.contexts[self.handle].save(wi)
    }

    pub fn get_context(&mut self) -> &mut Context {
        &mut self.contexts[self.handle]
    }

    pub fn remove_context(&mut self, id: usize) -> Context {
        for c in &mut self.contexts {
            c.id -= (c.id > id) as usize;
        }
        self.handle -= (self.handle > id) as usize;
        self.prev = match self.prev {
            Some(p) if p == id => None,
            Some(p) => Some(p - (p > id) as usize),
            None => None,
        };

        if let Some(split) = self.split {
            let adjust = |idx: usize| idx - (idx > id) as usize;
            if id == split.first || id == split.second {
                let survivor = if id == split.first {
                    adjust(split.second)
                } else {
                    adjust(split.first)
                };
                self.split = None;
                self.handle = survivor;
            } else {
                self.split = Some(SplitView {
                    first: adjust(split.first),
                    second: adjust(split.second),
                    ..split
                });
            }
        }

        self.contexts.remove(id)
    }

    pub fn get_cells(&mut self) -> &mut Cells {
        &mut self.contexts[self.handle].cells
    }

    pub fn num_contexts(&self) -> usize {
        self.contexts.len()
    }

    pub fn set_handle(&mut self, id: usize) {
        if id != self.handle {
            self.prev = Some(self.handle);
        }
        if let Some(split) = &mut self.split {
            if id == split.first {
                split.active = SplitPane::First;
            } else if id == split.second {
                split.active = SplitPane::Second;
            } else {
                match split.active {
                    SplitPane::First => split.first = id,
                    SplitPane::Second => split.second = id,
                }
            }
        }
        self.handle = id;
    }

    pub fn start_split(&mut self, direction: SplitDirection, second: usize) {
        self.split = Some(SplitView {
            direction,
            first: self.handle,
            second,
            active: SplitPane::First,
        });
    }

    pub fn other_pane(&self) -> Option<usize> {
        self.split.map(|split| match split.active {
            SplitPane::First => split.second,
            SplitPane::Second => split.first,
        })
    }
}
    
