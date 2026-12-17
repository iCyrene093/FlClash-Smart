// Copyright 2009 The Go Authors.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are
// met:
//
//    * Redistributions of source code must retain the above copyright
// notice, this list of conditions and the following disclaimer.
//    * Redistributions in binary form must reproduce the above
// copyright notice, this list of conditions and the following disclaimer
// in the documentation and/or other materials provided with the
// distribution.
//    * Neither the name of Google LLC nor the names of its
// contributors may be used to endorse or promote products derived from
// this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
// A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
// OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
// LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
// DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
// THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
// Port of Go sort.stable_func and symMerge_func. The pairwise tolerance is
// non-transitive, so even the comparison sequence can affect the first exit.
#![expect(
    clippy::indexing_slicing,
    reason = "SymMerge's two adjacent, nonempty ranges are bounded by the slice"
)]
pub fn stable(v: &mut [usize], less: impl Fn(usize, usize) -> bool) {
    for block in v.chunks_mut(20) {
        for i in 1..block.len() {
            let mut j = i;
            while j > 0 && less(block[j], block[j - 1]) {
                block.swap(j, j - 1);
                j -= 1;
            }
        }
    }
    let mut width = 20;
    while width < v.len() {
        for part in v.chunks_mut(2 * width) {
            if part.len() > width {
                merge(part, width, &less);
            }
        }
        width *= 2;
    }
}
fn merge(v: &mut [usize], m: usize, less: &impl Fn(usize, usize) -> bool) {
    let len = v.len();
    if m == 1 {
        let mut i = m;
        let mut j = len;
        while i < j {
            let h = (i + j) / 2;
            if less(v[h], v[0]) { i = h + 1 } else { j = h }
        }
        v[..i].rotate_left(1);
        return;
    }
    if len - m == 1 {
        let mut i = 0;
        let mut j = m;
        while i < j {
            let h = (i + j) / 2;
            if !less(v[m], v[h]) { i = h + 1 } else { j = h }
        }
        v[i..].rotate_right(1);
        return;
    }
    let mid = len / 2;
    let n = mid + m;
    let mut start = n.saturating_sub(len);
    let mut r = m.min(mid);
    while start < r {
        let c = (start + r) / 2;
        if !less(v[n - 1 - c], v[c]) {
            start = c + 1
        } else {
            r = c;
        }
    }
    let end = n - start;
    if start < m && m < end {
        v[start..end].rotate_left(m - start);
    }
    if start > 0 && start < mid {
        merge(&mut v[..mid], start, less);
    }
    if end > mid && end < len {
        merge(&mut v[mid..], end - mid, less);
    }
}
