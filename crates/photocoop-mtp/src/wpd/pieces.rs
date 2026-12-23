//! Reading a piece of a file from any offset.
//!
//! The stream WPD gives for a file starts from the beginning, and on many phones cannot jump
//! ahead. Android phones have an MTP operation that reads from an offset.

use photocoop_core::SourceError;

use super::Device;
use super::direct::handle_of;

/// Android's `GetPartialObject64`: object handle, offset (low and high half), length.
const GET_PARTIAL_OBJECT_64: u32 = 0x95C1;

impl Device {
    /// Reads up to `len` bytes of a file from `offset`; fewer only at the end of the file.
    pub(crate) fn read_at(&mut self, object_id: &str, offset: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        let params = [handle_of(object_id)?, offset as u32, (offset >> 32) as u32, len];
        self.fetch(GET_PARTIAL_OBJECT_64, &params, Some(len), "reading a piece of a file")
    }
}
