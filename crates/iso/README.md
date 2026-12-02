# recomp-iso

Pure-Rust reader and extractor for the XDVDFS / GDFX filesystem used on Xbox 360
(and original Xbox) disc images. Library name `iso`, command-line tool `iso-extract`.

## CLI

```sh
cargo run --release -p recomp-iso --bin iso-extract -- game.iso out_dir
```

Prints the detected layout, then progress on stderr (bytes done / total, percentage,
file count, current file; updated in place a few times per second), and a summary
(files, directories, bytes, elapsed time). File names keep the case they have on disc.

## Supported layouts

The game partition is found by looking for the `MICROSOFT*XBOX*MEDIA` volume
descriptor at sector 32 (2048-byte sectors) of each candidate partition:

| Layout | Partition offset | Typical source              |
|--------|------------------|-----------------------------|
| XGD2   | `0xFD90000`      | most Xbox 360 disc dumps    |
| XGD3   | `0x2080000`      | later Xbox 360 disc dumps   |
| XGD1   | `0x18300000`     | original Xbox disc dumps    |
| plain  | `0`              | extracted / rebuilt "xiso"  |

## Library

```rust
let image = iso::Image::open(path)?;
println!("{} at {:#x}", image.layout(), image.partition_offset());
for e in image.entries()? { /* path, is_dir, size, sector, attributes */ }
let summary = image.extract_all(out, &mut |p| { /* p.done_bytes, p.total_bytes, p.file */ })?;
```

`Image::from_reader` accepts any `Read + Seek + Send` source.

## Safety

The disc image is opened read-only and is never modified. Names that could escape the
output directory (`.`, `..`, or containing `/`, `\` or NUL) are rejected, directory
trees are bounds-checked and cycle-checked, and files are streamed in 1 MiB chunks,
so multi-gigabyte files are never held in memory.
