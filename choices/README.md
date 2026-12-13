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
    let selection = choices.choose(squares, 2, |a: i64, b: i64| a < b);
    assert(selection.complete);
    let best = selection.best.expect("nonempty price list");
    let key = best.bindings()[0];
    assert(best.value == 4 && key.name == "price" && key.index == 0);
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
- `choose(source, budget, better)` returns `Selection<T>` with `best: Option<Row<T>>` and `complete: bool`. The comparator receives the candidate first and current winner second. Supply a strict ordering such as `|a: i64, b: i64| a < b` for the minimum. Ties retain the first row.

Inspect `row.value` and `row.bindings()` to explain a result. The latter returns an independent vector of `Binding` records with `name: string` and `index: i64`. An empty complete selection means no candidate exists. An incomplete selection may still have a provisional winner. Incompleteness propagates through later operations. Budgets at or below zero allow no work. Inputs and results are eager, and an independent join can produce the full Cartesian product.

The benchmark examines 16 pairs from a four-row self-join.

## Run from the ecosystem checkout

```sh
hew run choices/examples/demo.hew
hew test choices
hew bench choices/benches/cost.hew
```

For a local consumer outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same import.
