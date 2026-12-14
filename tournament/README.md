# hew.tournament

Check one or more implementations of a function against a trusted reference,
see where each one goes wrong, and pick the fastest one that is always right.
Use it when you replace a simple, slow function with a clever, fast one.

```hew
import hew.tournament;

// The reference: obviously correct, and slow.
fn loop_sum(n: i64) -> i64 {
    var total = 0;
    for i in 0 .. n + 1 {
        total += i;
    }
    total
}

fn closed_form(n: i64) -> i64 {
    n * (n + 1) / 2
}

// A tempting shortcut that is wrong for odd n.
fn shortcut(n: i64) -> i64 {
    n / 2 * (n + 1)
}

fn equal(a: i64, b: i64) -> bool {
    a == b
}

fn report(inputs: Vec<i64>, score: tournament.Score) -> string {
    match score.first_failure {
        .Some(i) => f"{score.name}: {score.passed}/{score.total}, first wrong at n = {inputs[i]}",
        .None => f"{score.name}: {score.passed}/{score.total}",
    }
}

fn main() {
    let inputs = [0, 1, 2, 10, 999, 10000];
    let suite = tournament.reference(inputs, loop_sum);
    let scores = [
        tournament.evaluate("loop", suite, loop_sum, equal, 5),
        tournament.evaluate("shortcut", suite, shortcut, equal, 5),
        tournament.evaluate("closed form", suite, closed_form, equal, 5),
    ];
    for score in scores {
        println(report(inputs, score));
    }
    match tournament.fastest(scores) {
        .Some(best) => println(f"fastest correct: {best.name}"),
        .None => println("no candidate passed every case"),
    }
}
```

The example prints:

```text
loop: 6/6
shortcut: 4/6, first wrong at n = 1
closed form: 6/6
fastest correct: closed form
```

- `reference(inputs, oracle)` runs the trusted function once per input and keeps
  each input with its expected answer. Give every candidate the same suite.
- `evaluate(name, cases, candidate, same, rounds = 1)` runs the whole suite,
  even after a mismatch, and returns a `Score` with `total`, `passed`,
  `first_failure` (an index into the inputs) and `elapsed_ns`. With more than
  one round, `elapsed_ns` is the fastest round, which damps timing noise.
  Correctness is taken from the first round.
- `fastest(scores)` picks the quickest candidate that passed every case of a
  non-empty suite. `winner(scores, accept)` does the same with your own rule
  for which scores qualify. Both return `None` when nothing qualifies and keep
  the first of tied scores.
- `rank(scores, better)` sorts scores stably by your strict preference.

Candidates run in the calling process, so only compare functions you trust to
return. Timings come from the host clock and include the comparison function.
Treat them as a guide, and use `hew bench` before making speed claims.

## Run from the ecosystem checkout

```sh
hew run tournament/examples/demo.hew
hew test tournament
hew bench tournament/benches/cost.hew
```

For a program outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same import.
