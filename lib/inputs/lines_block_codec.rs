// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

use bytes::{Buf, BytesMut};
use tokio_util::codec::Decoder;

type LineLength = usize;
type BlockSize = usize;

enum BlockDecoderState {
    Normal,
    Discarding(LineLength),
}

/// A codec that accumulates multiple lines into a single block
/// of a given block size (however many lines fit).  
/// NOTE: The maximum line length is limited to the block size.
pub struct LinesBlockDecoder {
    block_size: usize,
    /// If true, the buffer will be flushed regardless of
    /// whether it is full or not.
    should_flush_buffer: bool,
    state: BlockDecoderState,
}

impl LinesBlockDecoder {
    pub fn new(block_size: usize) -> Self {
        Self {
            block_size,
            should_flush_buffer: false,
            state: BlockDecoderState::Normal,
        }
    }

    /// Flush the buffer regardless of whether it is full or not,
    /// on the next attemot to decode a block.  
    ///
    /// This is useful in situations such as when you want to
    /// ensure data is not buffered longer than a timeout.
    ///
    /// NOTE: you will have to set this before each attempt to decode,
    /// as it is reset after each successful decode call.
    pub fn flush_buffer_on_next_decode(&mut self) {
        self.should_flush_buffer = true;
    }
}

impl Decoder for LinesBlockDecoder {
    type Item = BytesMut;
    type Error = LinesBlockCodecError;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        if let BlockDecoderState::Discarding(mut discard_length) = &mut self.state {
            let nl_search_len = std::cmp::min(src.len(), self.block_size);
            if let Some(newline_offset) = src[..nl_search_len].iter().position(|&b| b == b'\n') {
                discard_length += newline_offset + 1;
                src.advance(newline_offset + 1);
                // switch back to non-discarding mode and inform of error
                self.state = BlockDecoderState::Normal;
                return Err(LinesBlockCodecError::LineLengthExceededBlockSize(
                    discard_length,
                    self.block_size,
                ));
            } else {
                self.state = BlockDecoderState::Discarding(discard_length + nl_search_len);
                src.advance(nl_search_len);
                return Ok(None);
            }
        }

        if self.should_flush_buffer == false && src.len() < self.block_size {
            return Ok(None);
        }

        let nl_search_len = std::cmp::min(src.len(), self.block_size);
        if let Some(last_newline_offset) = src[..nl_search_len].iter().rposition(|&b| b == b'\n') {
            let block = src.split_to(last_newline_offset + 1);
            // decode successful, reset should_flush_buffer
            self.should_flush_buffer = false;
            Ok(Some(block))
        } else {
            if src.len() >= self.block_size {
                // if we don't have a newline within block_size, we will discard all data until next new line
                self.state = BlockDecoderState::Discarding(self.block_size);
                src.advance(self.block_size);
            }
            Ok(None)
        }
    }

    fn decode_eof(&mut self, buf: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        loop {
            if buf.is_empty() {
                if let BlockDecoderState::Discarding(discard_length) = self.state {
                    // no data left, but we're in discarding mode, so we return an error.
                    // in next iteration, we will return Ok(None)
                    self.state = BlockDecoderState::Normal;
                    break Err(LinesBlockCodecError::LineLengthExceededBlockSize(
                        discard_length + 1, // +1 because we also count newline
                        self.block_size,
                    ));
                } else {
                    // EOF
                    break Ok(None);
                }
            } else {
                match self.decode(buf)? {
                    Some(val) => {
                        break Ok(Some(val));
                    }
                    None => {
                        if let BlockDecoderState::Discarding(_) = self.state {
                            // keep calling decode to come out of discarding mode
                            continue;
                        } else {
                            // we have data left that is less than block size.
                            // we return it as a block, emptying the buffer
                            break Ok(Some(buf.split()));
                        }
                    }
                }
            }
        }
    }
}

/// An error occurred while encoding or decoding a line.  
/// NOTE: Some errors are recoverable
#[derive(thiserror::Error, Debug)]
pub enum LinesBlockCodecError {
    /// The maximum line length was exceeded. (line length, max length).  
    /// NOTE: This error is recoverable. The line exceeding the limit is discarded.  
    /// NOTE: The next value from FramedRead will be None,
    /// and then normal operation will resume.  
    #[error("line length ({0}) exceeded block size ({1})")]
    LineLengthExceededBlockSize(LineLength, BlockSize),
    /// An IO error occurred.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng, RngCore};
    use rstest::*;

    #[fixture]
    fn dummy_lines_buffer(
        #[default(128 * 1024)] vec_size: usize,
        #[default(0)] min_line_size: usize,
        #[default(1024)] max_line_size: usize,
    ) -> Vec<u8> {
        let mut rng = rand::thread_rng();
        let mut whole_buffer = vec![1u8; vec_size];
        rng.fill_bytes(&mut whole_buffer);

        // replace all newlines with `1`
        whole_buffer.iter_mut().for_each(|b| {
            if *b == b'\n' {
                *b = 1;
            }
        });

        // insert `\n` at random positions that are less than block size
        let mut cursor = 0;
        while cursor < whole_buffer.len() && (vec_size - cursor) > max_line_size {
            let pos = rng.gen_range(min_line_size..max_line_size);
            whole_buffer[cursor + pos] = b'\n';
            cursor += pos + 1;
        }

        whole_buffer
    }

    #[rstest]
    fn lines_block_decoder_decode_empty() {
        let mut codec = LinesBlockDecoder::new(1024);
        let mut buf = BytesMut::new();
        let decoded = codec.decode(&mut buf).unwrap();
        assert_eq!(decoded, None);
        let decoded = codec.decode(&mut buf).unwrap();
        assert_eq!(decoded, None);
        let decoded = codec.decode_eof(&mut buf).unwrap();
        assert_eq!(decoded, None);
        let decoded = codec.decode_eof(&mut buf).unwrap();
        assert_eq!(decoded, None);
        assert!(buf.is_empty());
    }

    #[rstest]
    fn lines_block_decoder_decode_first_read(
        #[with(1024, 0, 100)] dummy_lines_buffer: Vec<u8>,
        #[values(101, 500, 2048)] block_size: usize,
    ) {
        let mut codec = LinesBlockDecoder::new(block_size);

        let mut buf = BytesMut::new();
        let buf_till_newline_before_block_size = if block_size < dummy_lines_buffer.len() {
            let newline_before_block_size = dummy_lines_buffer[..block_size]
                .iter()
                .rposition(|b| *b == b'\n')
                .unwrap();
            &dummy_lines_buffer[..=newline_before_block_size]
        } else {
            &dummy_lines_buffer
        };

        buf.extend_from_slice(&dummy_lines_buffer[..]);
        let rest_of_buffer = &dummy_lines_buffer[buf_till_newline_before_block_size.len()..];

        let decoded = if let Some(decoded) = codec.decode(&mut buf).unwrap() {
            decoded
        } else {
            codec.decode_eof(&mut buf).unwrap().unwrap()
        };
        assert_eq!(&decoded[..], &buf_till_newline_before_block_size[..]);

        let mut decoded_vec = vec![];
        while let Some(decoded) = codec.decode_eof(&mut buf).unwrap() {
            decoded_vec.extend_from_slice(&decoded[..]);
        }
        assert_eq!(&decoded_vec[..], &rest_of_buffer[..]);

        assert!(buf.is_empty());
    }

    /// partial reads
    #[rstest]
    fn lines_block_decoder_decode_partial_read(#[with(1024, 0, 100)] dummy_lines_buffer: Vec<u8>) {
        let block_size = 500;
        let mut codec = LinesBlockDecoder::new(block_size);

        let mut buf = BytesMut::new();
        buf.extend_from_slice(&dummy_lines_buffer[..300]);

        assert!(codec.decode(&mut buf).unwrap().is_none());

        buf.extend_from_slice(&dummy_lines_buffer[300..]);
        assert!(codec.decode(&mut buf).unwrap().is_some());
    }

    /// exceeds block length - discarding
    #[rstest]
    fn lines_block_decoder_decode_exceeds_block_length(
        #[with(1024, 300, 600)] dummy_lines_buffer: Vec<u8>,
    ) {
        let block_size = 200;
        let mut codec = LinesBlockDecoder::new(block_size);

        let mut buf = BytesMut::new();
        buf.extend_from_slice(&dummy_lines_buffer[..]);
        let first_newline = dummy_lines_buffer.iter().position(|b| *b == b'\n').unwrap();

        loop {
            let result = codec.decode(&mut buf);
            if result.is_err() {
                if let Err(LinesBlockCodecError::LineLengthExceededBlockSize(line_len, block_len)) =
                    result
                {
                    assert_eq!((line_len, block_len), (first_newline + 1, block_size));
                    break;
                } else {
                    assert!(
                        false,
                        "expected LineLengthExceededBlockSize error, but got: {result:?}"
                    );
                }
            } else {
                assert!(result.unwrap().is_none());
            }
        }
    }
}
