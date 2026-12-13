# hew.tournament

```hew
import hew.tournament;

fn double(n: i64) -> i64 {
    n * 2
}

fn add(n: i64) -> i64 {
    n + n
}

fn equal(a: i64, b: i64) -> bool {
    a == b
}

fn main() {
    let suite = tournament.reference([0, 1, 4], double);
    let score = tournament.evaluate("add", suite, add, equal);
    assert(score.passed == 3);
    println(f"{score.name} passed {score.passed} cases");
}
```

The example prints `add passed 3 cases`. Only use trusted functions that terminate. Each candidate runs in the caller's process.

- `reference(inputs, oracle)` computes reusable input and expected-value pairs. Use the same suite for every candidate.
- `evaluate(name, cases, candidate, same)` runs the full suite and returns a score with `total`, `passed`, zero-based `first_failure` and `elapsed_ns`. Timing includes comparison and iteration and excludes reference construction.
- `rank(scores, better)` returns a stable ranking under your strict preference. The insertion sort suits small candidate sets.
- `winner(scores, accept)` chooses the fastest acceptable score. `fastest(scores)` requires every case to pass and excludes empty suites. Both return `None` when no candidate qualifies and keep the first tied score.

A single elapsed time is sensitive to noise. Deterministic test clocks may report zero. Use the host clock and calibrated benchmarks for speed claims. The benchmark evaluates one candidate against four prepared cases.

## Run from the ecosystem checkout

```sh
hew run tournament/examples/demo.hew
hew test tournament
hew bench tournament/benches/cost.hew
```

For a local consumer outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same import.
