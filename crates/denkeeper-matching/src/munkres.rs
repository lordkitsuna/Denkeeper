//! The Munkres (Hungarian) assignment algorithm as Lidarr's `Munkres.cs`
//! has it (D177): the cheapest assignment of rows to columns, a
//! rectangular matrix padded square with zeros. Lidarr maps an album's
//! files to a release's tracks with it.
//!
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr), whose file is
//! Robert A. Pilgrim's under the MIT License:
//!
//! Copyright (c) 2000 Robert A. Pilgrim, Murray State University, Dept. of
//! Computer Science & Information Systems, Murray, Kentucky.
//!
//! Permission is hereby granted, free of charge, to any person obtaining a
//! copy of this software and associated documentation files (the
//! "Software"), to deal in the Software without restriction, including
//! without limitation the rights to use, copy, modify, merge, publish,
//! distribute, sublicense, and/or sell copies of the Software, and to
//! permit persons to whom the Software is furnished to do so, subject to
//! the following conditions:
//!
//! The above copyright notice and this permission notice shall be included
//! in all copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
//! OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
//! MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
//! NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//! DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
//! OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
//! USE OR OTHER DEALINGS IN THE SOFTWARE.

/// A cell's mark: upstream's 0, 1 (starred) and 2 (primed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    Star,
    Prime,
}

/// What the steps share; upstream's fields.
struct Solver {
    cost: Vec<Vec<f64>>,
    marks: Vec<Vec<Mark>>,
    row_cover: Vec<bool>,
    col_cover: Vec<bool>,
    n: usize,
    path_start: (usize, usize),
}

/// The step upstream's `Run` switches on.
#[derive(Debug, Clone, Copy)]
enum Step {
    Three,
    Four,
    Five,
    Six,
    Done,
}

/// Upstream's `Solution`: the assigned `(row, column)` pairs of the
/// original matrix, by row. `matrix` is rows of equal length; an empty
/// matrix or rows assigns nothing. Rows of a taller matrix, or columns of
/// a wider one, are left out.
#[must_use]
pub fn munkres(matrix: &[Vec<f64>]) -> Vec<(usize, usize)> {
    let rows = matrix.len();
    let cols = matrix.first().map_or(0, Vec::len);
    let n = rows.max(cols);
    if n == 0 {
        return Vec::new();
    }
    // Upstream's `PadMatrix`.
    let mut cost = vec![vec![0.0; n]; n];
    for (row, values) in matrix.iter().enumerate() {
        for (col, value) in values.iter().take(cols).enumerate() {
            cost[row][col] = *value;
        }
    }
    let mut solver = Solver {
        cost,
        marks: vec![vec![Mark::None; n]; n],
        row_cover: vec![false; n],
        col_cover: vec![false; n],
        n,
        path_start: (0, 0),
    };
    solver.step_one();
    solver.step_two();
    let mut step = Step::Three;
    loop {
        step = match step {
            Step::Three => solver.step_three(),
            Step::Four => solver.step_four(),
            Step::Five => solver.step_five(),
            Step::Six => solver.step_six(),
            Step::Done => break,
        };
    }
    solver
        .marks
        .iter()
        .take(rows)
        .enumerate()
        .flat_map(|(row, marks)| {
            marks
                .iter()
                .take(cols)
                .enumerate()
                .filter(|(_, mark)| **mark == Mark::Star)
                .map(move |(col, _)| (row, col))
        })
        .collect()
}

/// Upstream's `Cost`: the original costs of [`munkres`]'s assignment.
#[must_use]
pub fn munkres_cost(matrix: &[Vec<f64>]) -> f64 {
    munkres(matrix)
        .into_iter()
        .map(|(row, col)| matrix[row][col])
        .sum()
}

impl Solver {
    /// Each row's smallest value taken from the row.
    fn step_one(&mut self) {
        for row in &mut self.cost {
            let min = row.iter().copied().fold(row[0], f64::min);
            for value in row.iter_mut() {
                *value -= min;
            }
        }
    }

    /// A zero with no starred zero in its row or column is starred. Zeros
    /// are exact, as upstream's: subtracting a minimum leaves exactly 0.
    fn step_two(&mut self) {
        for r in 0..self.n {
            for c in 0..self.n {
                if self.cost[r][c] == 0.0 && !self.row_cover[r] && !self.col_cover[c] {
                    self.marks[r][c] = Mark::Star;
                    self.row_cover[r] = true;
                    self.col_cover[c] = true;
                }
            }
        }
        self.clear_covers();
    }

    /// Columns with a starred zero covered; done when all are.
    fn step_three(&mut self) -> Step {
        for r in 0..self.n {
            for c in 0..self.n {
                if self.marks[r][c] == Mark::Star {
                    self.col_cover[c] = true;
                }
            }
        }
        if self.col_cover.iter().filter(|covered| **covered).count() >= self.n {
            Step::Done
        } else {
            Step::Four
        }
    }

    /// The first uncovered zero, by row then column (an exact zero, as
    /// upstream's).
    fn find_a_zero(&self) -> Option<(usize, usize)> {
        (0..self.n).find_map(|r| {
            (0..self.n)
                .find(|&c| self.cost[r][c] == 0.0 && !self.row_cover[r] && !self.col_cover[c])
                .map(|c| (r, c))
        })
    }

    /// The last column of `row` marked `mark`, as upstream's searches.
    fn last_in_row(&self, row: usize, mark: Mark) -> Option<usize> {
        (0..self.n).rev().find(|&c| self.marks[row][c] == mark)
    }

    /// Uncovered zeros primed; a row with a star covered, its star's
    /// column uncovered.
    fn step_four(&mut self) -> Step {
        loop {
            let Some((row, col)) = self.find_a_zero() else {
                return Step::Six;
            };
            self.marks[row][col] = Mark::Prime;
            match self.last_in_row(row, Mark::Star) {
                Some(star) => {
                    self.row_cover[row] = true;
                    self.col_cover[star] = false;
                }
                None => {
                    self.path_start = (row, col);
                    return Step::Five;
                }
            }
        }
    }

    /// The alternating path of primes and stars from step four's prime:
    /// stars unstarred, primes starred.
    fn step_five(&mut self) -> Step {
        let mut path = vec![self.path_start];
        loop {
            let col = path[path.len() - 1].1;
            let Some(row) = (0..self.n)
                .rev()
                .find(|&r| self.marks[r][col] == Mark::Star)
            else {
                break;
            };
            path.push((row, col));
            // Upstream keeps the column of the last search when the row
            // has no prime; there always is one.
            let prime = self.last_in_row(row, Mark::Prime).unwrap_or(col);
            path.push((row, prime));
        }
        for (r, c) in path {
            self.marks[r][c] = if self.marks[r][c] == Mark::Star {
                Mark::None
            } else {
                Mark::Star
            };
        }
        self.clear_covers();
        for row in &mut self.marks {
            for mark in row.iter_mut() {
                if *mark == Mark::Prime {
                    *mark = Mark::None;
                }
            }
        }
        Step::Three
    }

    /// The smallest uncovered value added to covered rows and taken from
    /// uncovered columns.
    fn step_six(&mut self) -> Step {
        let mut min = f64::MAX;
        for r in 0..self.n {
            for c in 0..self.n {
                if !self.row_cover[r] && !self.col_cover[c] && min > self.cost[r][c] {
                    min = self.cost[r][c];
                }
            }
        }
        for r in 0..self.n {
            for c in 0..self.n {
                if self.row_cover[r] {
                    self.cost[r][c] += min;
                }
                if !self.col_cover[c] {
                    self.cost[r][c] -= min;
                }
            }
        }
        Step::Four
    }

    fn clear_covers(&mut self) {
        self.row_cover.fill(false);
        self.col_cover.fill(false);
    }
}
