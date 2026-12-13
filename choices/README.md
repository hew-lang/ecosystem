# hew.choices

```hew
import hew.choices;

fn product(a: i64, b: i64) -> i64 {
    a * b
}

fn main() {
    let x = choices.dimension("price", [2, 5]);
    let squares = choices.combine(x, x, 4, product);
    assert(squares.complete && squares.rows.len() == 2);
    for row in squares.rows {
        println(row.value);
    }
}
```

The example prints `4` and `25`. Both inputs refer to the same decision, so the product can only use matching indices. Replace the second input with `choices.dimension("other", [2, 5])` for all four products.

## Decision identity and limits

- `dimension(name, values)` identifies each alternative by name and original index. Use a fresh name for independence. Reusing a name asserts that the same indices describe the same alternatives, even across differently typed values. The library cannot check this assertion.
- `map(source, transform)` and `filter(source, keep)` preserve these identities. Filtering never renumbers surviving rows.
- `combine(left, right, budget, join)` examines pairs in left-major order. It merges compatible bindings and calls the join only for matches. Each examined pair costs one unit, even when incompatible.
- `choose(source, budget, better)` returns an optional winning row and a completeness flag. Supply a strict ordering such as `|a: i64, b: i64| a < b` for the minimum. Ties retain the first row.

Inspect `rows[i].bindings` to explain a result. An empty complete selection means no candidate exists. An incomplete selection may still have a provisional winner. Incompleteness propagates through later operations. Budgets at or below zero allow no work. Inputs and results are eager, and an independent join can produce the full Cartesian product.

The benchmark examines 16 pairs from a four-row self-join.

## Run from the ecosystem checkout

```sh
hew run choices/examples/demo.hew
hew test choices
hew bench choices/benches/cost.hew
```

For a local consumer outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same import.
