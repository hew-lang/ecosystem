# hew.lenses

```hew
import hew.lenses;

type Point {
    x: i64;
    y: i64;
}

fn read_x(p: Point) -> i64 {
    p.x
}

fn write_x(p: Point, x: i64) -> Point {
    Point { x: x, y: p.y }
}

fn main() {
    let point = Point { x: 3, y: 8 };
    let x = lenses.focus(read_x, write_x);
    assert(x.lawful(point, 5, 9, |p: Point, q: Point| p.x == q.x && p.y == q.y, |a: i64, b: i64| a == b));
    let moved = x.update(point, |n: i64| n + 2);
    assert(moved.y == 8 && point.x == 3);
    println(moved.x);
}
```

The example prints `5` and keeps the original point unchanged. Use `focus(read, write)` with an explicit setter that copies unrelated fields.

- `get(source)` reads the focus. `put(source, value)` returns the replacement source.
- `update(source, change)` reads, transforms and writes the focus.
- `compose(outer, inner)` consumes both lenses and returns a two-level `Nested` with the same three operations. An update reads the outer focus once. Composition accepts two base lenses. For deeper paths write a named getter and setter for one segment, since a `Nested` cannot itself be passed to `compose`.
- `each(lens, sources, change)` updates each member of a vector. `at(values, index, change)` returns `None` for a negative or absent index.
- `lawful(source, a, b, same_source, same_focus)` samples three laws. Writing back the observed focus should preserve the source. Reading after writing should recover the written value. A second write should supersede the first. Test representative inputs with application-specific equality.

The benchmark constructs an integer field lens and replaces one coordinate. See [callback ownership](../docs/value-library-limitations.md) for the composition boundary.

## Run from the ecosystem checkout

```sh
hew run lenses/examples/demo.hew
hew test lenses
hew bench lenses/benches/cost.hew
```

For a local consumer outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same import.
