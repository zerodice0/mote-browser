use flate2::{
    Compression, Decompress, FlushDecompress, Status,
    write::{DeflateEncoder, GzDecoder, GzEncoder, ZlibEncoder},
};
use rquickjs::{ArrayBuffer, Ctx, Exception, Function, Object, object::Property};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::{self, Write},
    rc::Rc,
};

const LIMIT: usize = 64 * 1024 * 1024;
const MAX_ACTIVE: usize = 64;
const MAX_GZIP_HEADER: usize = 1024 * 1024;
const OUTPUT_LIMIT: &str = "Decompressed data exceeds 64 MiB";

#[derive(Default)]
struct Output {
    chunk: Vec<u8>,
    remaining: Option<usize>,
}

impl Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if let Some(remaining) = &mut self.remaining {
            *remaining = remaining.checked_sub(data.len()).ok_or_else(|| io::Error::other(OUTPUT_LIMIT))?;
        }
        self.chunk.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Inflate {
    stream: Decompress,
    output: Output,
    ended: bool,
}

impl Inflate {
    fn push(&mut self, mut input: &[u8], finish: bool) -> io::Result<Vec<u8>> {
        let mut chunk = [0; 32 * 1024];
        while !self.ended {
            let before_in = self.stream.total_in();
            let before_out = self.stream.total_out();
            let status = self.stream.decompress(input, &mut chunk, FlushDecompress::None).map_err(io::Error::other)?;
            let consumed = (self.stream.total_in() - before_in) as usize;
            let produced = (self.stream.total_out() - before_out) as usize;
            self.output.write_all(&chunk[..produced])?;
            input = &input[consumed..];
            self.ended = status == Status::StreamEnd;
            if consumed == 0 && produced == 0 {
                break;
            }
            if input.is_empty() && produced < chunk.len() && !finish {
                break;
            }
        }
        if !input.is_empty() || finish && !self.ended {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid or truncated compressed data"));
        }
        Ok(std::mem::take(&mut self.output.chunk))
    }
}

enum Codec {
    Gzip(GzEncoder<Output>),
    Zlib(ZlibEncoder<Output>),
    Raw(DeflateEncoder<Output>),
    Gunzip { writer: GzDecoder<Output>, header_remaining: usize },
    Inflate(Inflate),
}

impl Codec {
    fn new(format: &str, decompress: bool) -> Option<Self> {
        let mut output = Output::default();
        if decompress {
            output.remaining = Some(LIMIT);
        }
        let level = Compression::default();
        Some(match (format, decompress) {
            ("gzip", false) => Self::Gzip(GzEncoder::new(output, level)),
            ("deflate", false) => Self::Zlib(ZlibEncoder::new(output, level)),
            ("deflate-raw", false) => Self::Raw(DeflateEncoder::new(output, level)),
            ("gzip", true) => Self::Gunzip { writer: GzDecoder::new(output), header_remaining: MAX_GZIP_HEADER },
            ("deflate" | "deflate-raw", true) => {
                Self::Inflate(Inflate { stream: Decompress::new(format == "deflate"), output, ended: false })
            }
            _ => return None,
        })
    }

    fn push(&mut self, input: &[u8], finish: bool) -> io::Result<Vec<u8>> {
        macro_rules! push {
            ($writer:expr, $bytes:expr) => {{
                $writer.write_all($bytes)?;
                if finish {
                    $writer.try_finish()?;
                }
                Ok(std::mem::take(&mut $writer.get_mut().chunk))
            }};
        }
        match self {
            Self::Gzip(writer) => push!(writer, input),
            Self::Zlib(writer) => push!(writer, input),
            Self::Raw(writer) => push!(writer, input),
            Self::Gunzip { writer, header_remaining } => {
                let mut input = input;
                while !input.is_empty() && writer.header().is_none() {
                    if *header_remaining == 0 {
                        return Err(io::Error::other("Gzip header exceeds 1 MiB"));
                    }
                    let n = writer.write(&input[..input.len().min(*header_remaining)])?;
                    if n == 0 && writer.header().is_none() {
                        return Err(io::Error::new(io::ErrorKind::WriteZero, "Invalid gzip header"));
                    }
                    *header_remaining -= n;
                    input = &input[n..];
                }
                push!(writer, input)
            }
            Self::Inflate(reader) => reader.push(input, finish),
        }
    }
}

struct Codecs {
    next: u32,
    active: HashMap<u32, Codec>,
    quota: Rc<Cell<usize>>,
}

impl Codecs {
    fn remove(&mut self, id: u32) {
        if self.active.remove(&id).is_some() {
            self.quota.set(self.quota.get() - 1);
        }
    }
}

impl Drop for Codecs {
    fn drop(&mut self) {
        self.quota.set(self.quota.get() - self.active.len());
    }
}

pub(super) fn install<'js>(ctx: &Ctx<'js>, n: &Object<'js>, quota: Rc<Cell<usize>>) -> rquickjs::Result<()> {
    let state = Rc::new(RefCell::new(Codecs { next: 0, active: HashMap::new(), quota }));
    let create = state.clone();
    n.prop(
        "codecNew",
        Property::from(Function::new(ctx.clone(), move |ctx: Ctx<'js>, format: String, decompress: bool| {
            let mut state = create.borrow_mut();
            if state.quota.get() >= MAX_ACTIVE {
                return Err(Exception::throw_dom(&ctx, "QuotaExceededError", "Too many active compression streams"));
            }
            let codec = Codec::new(&format, decompress)
                .ok_or_else(|| Exception::throw_type(&ctx, "Invalid compression format"))?;
            let id = state
                .next
                .checked_add(1)
                .ok_or_else(|| Exception::throw_dom(&ctx, "QuotaExceededError", "Compression stream IDs exhausted"))?;
            state.next = id;
            state.active.insert(id, codec);
            state.quota.set(state.quota.get() + 1);
            Ok(f64::from(id))
        })?),
    )?;
    let push = state.clone();
    n.prop(
        "codecPush",
        Property::from(Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, id: u32, input: ArrayBuffer<'js>, finish: bool| {
                let output = {
                    // Codec::push cannot run JavaScript while the buffer is borrowed.
                    let bytes = unsafe { input.as_bytes() }
                        .ok_or_else(|| Exception::throw_type(&ctx, "Compression input is detached"))?;
                    let mut state = push.borrow_mut();
                    let codec = state
                        .active
                        .get_mut(&id)
                        .ok_or_else(|| Exception::throw_type(&ctx, "Compression stream is closed"))?;
                    let output = codec.push(bytes, finish);
                    if finish || output.is_err() {
                        state.remove(id);
                    }
                    output
                };
                let output = output.map_err(|error| Exception::throw_type(&ctx, &error.to_string()))?;
                ArrayBuffer::new_copy(ctx, output).inspect_err(|_| push.borrow_mut().remove(id))
            },
        )?),
    )?;
    n.prop("codecDrop", Property::from(Function::new(ctx.clone(), move |id: u32| state.borrow_mut().remove(id))?))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_stream_limit_is_shared_and_released_with_the_realm() {
        let runtime = rquickjs::Runtime::new().unwrap();
        let first = rquickjs::Context::full(&runtime).unwrap();
        let second = rquickjs::Context::full(&runtime).unwrap();
        let quota = Rc::new(Cell::new(MAX_ACTIVE - 1));
        first.with(|ctx| {
            let n = ctx.globals();
            install(&ctx, &n, quota.clone()).unwrap();
            assert_eq!(ctx.eval::<u32, _>("codecNew('gzip', false)").unwrap(), 1);
        });
        second.with(|ctx| {
            install(&ctx, &ctx.globals(), quota.clone()).unwrap();
            assert!(matches!(ctx.eval::<u32, _>("codecNew('gzip', false)"), Err(rquickjs::Error::Exception)));
            let error = ctx.catch().into_object().unwrap();
            assert_eq!(error.get::<_, String>("name").unwrap(), "QuotaExceededError");
        });
        drop(first);
        runtime.run_gc();
        second.with(|ctx| {
            assert_eq!(ctx.eval::<u32, _>("codecNew('gzip', false)").unwrap(), 1);
            ctx.eval::<(), _>("codecDrop(1)").unwrap();
            assert_eq!(ctx.eval::<u32, _>("codecNew('gzip', false)").unwrap(), 2);
        });
    }

    #[test]
    fn formats_round_trip_across_single_byte_boundaries() {
        let data = "압축 스트림의 일부는 청크 경계를 넘습니다.".as_bytes().repeat(10);
        for format in ["gzip", "deflate", "deflate-raw"] {
            let mut encoder = Codec::new(format, false).unwrap();
            let mut encoded = encoder.push(&data[..17], false).unwrap();
            encoded.extend(encoder.push(&data[17..], true).unwrap());
            let mut decoder = Codec::new(format, true).unwrap();
            let mut decoded = Vec::new();
            for byte in encoded.chunks(1) {
                decoded.extend(decoder.push(byte, false).unwrap());
            }
            decoded.extend(decoder.push(&[], true).unwrap());
            assert_eq!(decoded, data);
            let mut decoder = Codec::new(format, true).unwrap();
            assert!(decoder.push(&encoded[..encoded.len() - 1], true).is_err());
            let mut decoder = Codec::new(format, true).unwrap();
            encoded.push(0);
            assert!(decoder.push(&encoded, true).is_err());
        }
    }

    #[test]
    fn decompression_limit_applies_across_output_chunks() {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&[1; 2048]).unwrap();
        encoder.flush().unwrap();
        let first = std::mem::take(encoder.get_mut());
        encoder.write_all(&[2; 2048]).unwrap();
        let last = encoder.finish().unwrap();
        let mut inflater = Inflate {
            stream: Decompress::new(true),
            output: Output { chunk: Vec::new(), remaining: Some(3072) },
            ended: false,
        };
        assert_eq!(inflater.push(&first, false).unwrap(), vec![1; 2048]);
        assert_eq!(inflater.push(&last, true).unwrap_err().to_string(), OUTPUT_LIMIT);
    }
}
