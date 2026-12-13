# hew.bidirectional

```hew
import hew.bidirectional;

fn up(n: i64) -> i64 {
    n + 1
}

fn down(n: i64) -> i64 {
    n - 1
}

fn port(n: i64) -> Result<i64, string> {
    if n < 1 || n > 65535 {
        return .Err("invalid port");
    }
    .Ok(n)
}

fn main() {
    let offset = bidirectional.pair(up, down);
    assert(offset.backward(5) == 4);
    let ports = bidirectional.checked(port, port);
    assert(ports.normalize(443).expect("valid port") == 443);
    match ports.forward(0) {
        .Err(reason) => assert(reason == "invalid port"),
        .Ok(_) => panic("accepted port zero"),
    }
    println(offset.forward(4));
}
```

The example prints `5`. Choose a domain on which both functions are defined. The offset example assumes arithmetic stays in range.

- `pair(encode, decode)` supplies `forward(a)` and `backward(b)`. `inverse()` consumes the pair and swaps directions.
- `normalize(a)` decodes the encoded value. `round_trip(a, same)` compares it with the original using your equality or tolerance. Lossy pairs may deliberately canonicalize their input.
- `compose(first, second)` owns two pairs. The returned `Chain` cannot be passed into another `compose`. For more stages, supply named functions for a combined segment. The chain runs them in order going forward and in reverse order going backward.
- `checked(encode, decode)` accepts two functions returning `Result` with the same error type. Its `forward`, `backward` and `normalize` methods propagate failures. A failed encode skips the decode.

The benchmark constructs a pair and normalizes an integer. See [callback ownership](../docs/value-library-limitations.md) for the composition boundary.

## Run from the ecosystem checkout

```sh
hew run bidirectional/examples/demo.hew
hew test bidirectional
hew bench bidirectional/benches/cost.hew
```

For a local consumer outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same import.
