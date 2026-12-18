//! Small changes to the description of the model, made in memory when it is loaded: its files
//! stay as they were downloaded, and the numbers it gives do not change.
//!
//! The description is an ONNX file, in the format of Protocol Buffers: a list of fields, each a
//! number and a value. Only the steps of the graph are looked at; all the rest is copied as is.

/// Fields of the messages of ONNX.
const MODEL_GRAPH: u64 = 7;
const GRAPH_NODE: u64 = 1;
const NODE_OPERATION: u64 = 4;
const NODE_ATTRIBUTE: u64 = 5;
const ATTRIBUTE_NAME: u64 = 1;

/// `accuracy_level = 4`, an integer: the multiplications may be made with 8-bit numbers.
const EIGHT_BIT: &[u8] = b"\x0a\x0eaccuracy_level\x18\x04\xa0\x01\x02";

/// Lets the processor multiply with 8-bit numbers, as the weights are: without being told, it
/// first turns them into larger ones, and takes longer.
pub(crate) fn for_processor(model: &[u8]) -> Option<Vec<u8>> {
    change_steps(model, b"MatMulNBits", |step| {
        let mut step = step.to_vec();
        put(&mut step, NODE_ATTRIBUTE, EIGHT_BIT);
        Some(step)
    })
}

/// Removes from the steps that reshape a setting about sizes of zero, which DirectML refuses and
/// a picture never needs.
pub(crate) fn for_graphics_card(model: &[u8]) -> Option<Vec<u8>> {
    change_steps(model, b"Reshape", |step| {
        let mut kept = Vec::with_capacity(step.len());
        for field in Fields(step) {
            let field = field?;
            let allow_zero = field.number == NODE_ATTRIBUTE
                && Fields(field.value)
                    .flatten()
                    .any(|f| f.number == ATTRIBUTE_NAME && f.value == b"allowzero");
            if !allow_zero {
                kept.extend_from_slice(field.whole);
            }
        }
        Some(kept)
    })
}

/// Copies a model, with `change` made to the steps that do `operation`. `None` when it is not a
/// model.
fn change_steps(
    model: &[u8],
    operation: &[u8],
    change: impl Fn(&[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(model.len() + model.len() / 8);
    for field in Fields(model) {
        let field = field?;
        if field.number != MODEL_GRAPH {
            out.extend_from_slice(field.whole);
            continue;
        }
        let mut graph = Vec::with_capacity(field.value.len());
        for part in Fields(field.value) {
            let part = part?;
            let wanted = part.number == GRAPH_NODE
                && Fields(part.value).flatten().any(|f| f.number == NODE_OPERATION && f.value == operation);
            if wanted {
                put(&mut graph, GRAPH_NODE, &change(part.value)?);
            } else {
                graph.extend_from_slice(part.whole);
            }
        }
        put(&mut out, MODEL_GRAPH, &graph);
    }
    Some(out)
}

struct Field<'a> {
    number: u64,
    /// What it holds, for text, bytes and messages; empty for numbers.
    value: &'a [u8],
    /// All its bytes, as they are in the file.
    whole: &'a [u8],
}

/// The fields of a message; `None` for one that cannot be read, then nothing more.
struct Fields<'a>(&'a [u8]);

impl<'a> Iterator for Fields<'a> {
    type Item = Option<Field<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let field = read(self.0);
        self.0 = field.as_ref().map_or(&[], |f| &self.0[f.whole.len()..]);
        Some(field)
    }
}

fn read(bytes: &[u8]) -> Option<Field<'_>> {
    let (key, start) = read_number(bytes, 0)?;
    let (start, end) = match key & 7 {
        0 => {
            let end = read_number(bytes, start)?.1;
            (end, end)
        }
        1 => (start + 8, start + 8),
        2 => {
            let (length, start) = read_number(bytes, start)?;
            (start, start.checked_add(usize::try_from(length).ok()?)?)
        }
        5 => (start + 4, start + 4),
        _ => return None,
    };
    Some(Field { number: key >> 3, value: bytes.get(start..end)?, whole: bytes.get(..end)? })
}

/// The number at `at`, 7 bits a byte, and where it ends.
fn read_number(bytes: &[u8], mut at: usize) -> Option<(u64, usize)> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(at)?;
        at += 1;
        number |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Some((number, at));
        }
    }
    None
}

/// Adds a field that holds bytes.
fn put(out: &mut Vec<u8>, number: u64, value: &[u8]) {
    for mut n in [number << 3 | 2, value.len() as u64] {
        while n > 127 {
            out.push(n as u8 & 127 | 128);
            n >>= 7;
        }
        out.push(n as u8);
    }
    out.extend_from_slice(value);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(fields: &[(u64, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (number, value) in fields {
            put(&mut out, *number, value);
        }
        out
    }

    /// A model with one step, a name of more than 127 bytes and a version number.
    fn model(operation: &[u8], attributes: &[&[u8]]) -> Vec<u8> {
        let mut step = message(&[(1, b"input"), (2, b"output"), (NODE_OPERATION, operation)]);
        for attribute in attributes {
            put(&mut step, NODE_ATTRIBUTE, attribute);
        }
        let other = message(&[(NODE_OPERATION, b"Add")]);
        let graph = message(&[(GRAPH_NODE, &step), (GRAPH_NODE, &other), (2, &[b'g'; 300])]);
        let mut model = vec![8, 10];
        put(&mut model, MODEL_GRAPH, &graph);
        model
    }

    #[test]
    fn multiplications_get_the_8_bit_setting() {
        let changed = for_processor(&model(b"MatMulNBits", &[])).unwrap();
        assert_eq!(changed, model(b"MatMulNBits", &[EIGHT_BIT]));
        // Its own name and length, as the format wants them.
        assert_eq!(EIGHT_BIT[1] as usize, "accuracy_level".len());
    }

    #[test]
    fn reshapes_lose_only_the_setting_about_zero() {
        let allow_zero = message(&[(ATTRIBUTE_NAME, b"allowzero")]);
        let other = message(&[(ATTRIBUTE_NAME, b"other")]);
        let changed = for_graphics_card(&model(b"Reshape", &[&allow_zero, &other])).unwrap();
        assert_eq!(changed, model(b"Reshape", &[&other]));
    }

    #[test]
    fn the_rest_is_copied_and_damaged_files_are_refused() {
        let whole = model(b"Gather", &[]);
        assert_eq!(for_processor(&whole).unwrap(), whole);
        assert!(for_processor(&whole[..whole.len() - 1]).is_none());
        assert!(for_processor(&[0xff; 12]).is_none());
    }
}
