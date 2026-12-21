//! What the app and the program of the model say to each other, for the search by description.
//! The app starts that program and writes questions to its standard input, a picture or some
//! words each; the numbers come back from its standard output, one answer for each question. Both
//! are always of the same version.

use std::io::{self, Read, Write};

/// An answer is a few thousand bytes: a longer one is not an answer.
const LONGEST: u32 = 1 << 20;

/// A description is a sentence or two: longer words are not a description.
pub const LONGEST_WORDS: usize = 1 << 12;

/// What the app asks the numbers of.
#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    /// Its width, its height, its pixels: three bytes each.
    Picture(usize, usize, Vec<u8>),
    /// A description of what to look for.
    Words(String),
}

/// What the program of the model says: once when it starts, then for each question.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// The model is loaded.
    Ready,
    /// The numbers of the picture or of the words.
    Numbers(Vec<f32>),
    /// The picture is empty or too narrow to be looked at.
    TooNarrow,
    /// Why there is no model, or no numbers.
    Failed(String),
}

/// Sends a picture: three bytes a pixel, `width * height * 3` in all.
pub fn send_picture(to: &mut impl Write, width: usize, height: usize, rgb: &[u8]) -> io::Result<()> {
    if size(width, height) != Some(rgb.len()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the picture has the wrong size"));
    }
    to.write_all(b"p")?;
    to.write_all(&(width as u32).to_le_bytes())?;
    to.write_all(&(height as u32).to_le_bytes())?;
    to.write_all(rgb)?;
    to.flush()
}

/// Sends the words of a description, [`LONGEST_WORDS`] bytes at most.
pub fn send_words(to: &mut impl Write, words: &str) -> io::Result<()> {
    if words.len() > LONGEST_WORDS {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the description is too long"));
    }
    to.write_all(b"w")?;
    to.write_all(&(words.len() as u32).to_le_bytes())?;
    to.write_all(words.as_bytes())?;
    to.flush()
}

/// Waits for a question. Fails when the app is gone.
pub fn next_question(from: &mut impl Read) -> io::Result<Question> {
    let mut kind = [0];
    from.read_exact(&mut kind)?;
    match kind[0] {
        b'p' => {
            let (width, height) = (number(from)? as usize, number(from)? as usize);
            let mut rgb = vec![0; size(width, height).ok_or(io::ErrorKind::InvalidData)?];
            from.read_exact(&mut rgb)?;
            Ok(Question::Picture(width, height, rgb))
        }
        b'w' => {
            let length = number(from)? as usize;
            if length > LONGEST_WORDS {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut words = vec![0; length];
            from.read_exact(&mut words)?;
            Ok(Question::Words(String::from_utf8(words).map_err(|_| io::ErrorKind::InvalidData)?))
        }
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

pub fn send_answer(to: &mut impl Write, answer: &Answer) -> io::Result<()> {
    let (kind, body) = match answer {
        Answer::Ready => (b'r', Vec::new()),
        Answer::Numbers(numbers) => (b'n', numbers.iter().flat_map(|n| n.to_le_bytes()).collect()),
        Answer::TooNarrow => (b't', Vec::new()),
        Answer::Failed(why) => (b'f', why.as_bytes().to_vec()),
    };
    to.write_all(&[kind])?;
    to.write_all(&(body.len() as u32).to_le_bytes())?;
    to.write_all(&body)?;
    to.flush()
}

/// Waits for an answer. Fails when the program of the model is gone.
pub fn next_answer(from: &mut impl Read) -> io::Result<Answer> {
    let mut kind = [0];
    from.read_exact(&mut kind)?;
    let length = number(from)?;
    if length > LONGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; length as usize];
    from.read_exact(&mut body)?;
    match kind[0] {
        b'r' => Ok(Answer::Ready),
        b'n' => Ok(Answer::Numbers(
            body.as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).collect(),
        )),
        b't' => Ok(Answer::TooNarrow),
        b'f' => Ok(Answer::Failed(String::from_utf8_lossy(&body).into_owned())),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

fn number(from: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    from.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

/// The bytes of a picture, when it is no larger than a photo can be.
fn size(width: usize, height: usize) -> Option<usize> {
    (width.max(height) <= 1 << 14).then(|| width * height * 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_and_answers_arrive_as_they_were_sent() {
        let mut line = Vec::new();
        send_picture(&mut line, 2, 1, &[1, 2, 3, 4, 5, 6]).unwrap();
        send_words(&mut line, "il caffè sul tavolo").unwrap();
        send_picture(&mut line, 0, 0, &[]).unwrap();
        send_words(&mut line, "").unwrap();
        let mut from = line.as_slice();
        assert_eq!(next_question(&mut from).unwrap(), Question::Picture(2, 1, vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(next_question(&mut from).unwrap(), Question::Words("il caffè sul tavolo".into()));
        assert_eq!(next_question(&mut from).unwrap(), Question::Picture(0, 0, vec![]));
        assert_eq!(next_question(&mut from).unwrap(), Question::Words(String::new()));
        // The app is gone.
        assert_eq!(next_question(&mut from).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);

        let answers = [
            Answer::Ready,
            Answer::Numbers(vec![0.5, -1.25]),
            Answer::TooNarrow,
            Answer::Failed("perché no".into()),
        ];
        let mut line = Vec::new();
        for answer in &answers {
            send_answer(&mut line, answer).unwrap();
        }
        let mut from = line.as_slice();
        for answer in answers {
            assert_eq!(next_answer(&mut from).unwrap(), answer);
        }
        assert_eq!(next_answer(&mut from).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        assert!(send_picture(&mut Vec::new(), 2, 2, &[0; 3]).is_err());
        assert!(send_words(&mut Vec::new(), &"a".repeat(LONGEST_WORDS + 1)).is_err());
        // A picture of four billion pixels a side, words and an answer as long, broken letters.
        for bad in [
            &[b'p', 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF][..],
            &[b'w', 0xFF, 0xFF, 0xFF, 0xFF],
            &[b'w', 1, 0, 0, 0, 0xFF],
            b"?",
        ] {
            assert_eq!(next_question(&mut &*bad).unwrap_err().kind(), io::ErrorKind::InvalidData, "{bad:?}");
        }
        let endless = [b'n', 0xFF, 0xFF, 0xFF, 0xFF];
        assert_eq!(next_answer(&mut endless.as_slice()).unwrap_err().kind(), io::ErrorKind::InvalidData);
        let unknown = [b'?', 0, 0, 0, 0];
        assert_eq!(next_answer(&mut unknown.as_slice()).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
