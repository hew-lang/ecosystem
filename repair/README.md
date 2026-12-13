# hew.repair

```hew
import hew.repair;

fn allowed(a: i64, b: i64) -> bool {
    b >= 0 && b <= a
}

fn loss(a: i64, b: i64) -> i64 {
    a - b
}

fn equal(a: i64, b: i64) -> bool {
    a == b
}

fn main() {
    let small = repair.propose(8, "small", |n: i64| n - 2, allowed, loss);
    let large = repair.propose(8, "large", |n: i64| n - 5, allowed, loss);
    let winner = repair.cheapest([large, small]).expect("feasible");
    let next = repair.apply(8, winner, equal, allowed).expect("valid");
    assert(next == 6);
    println(winner.policy());
}
```

The example prints `small`. Both policies reduce the same starting value. The smaller reduction has lower cost.

1. Call `propose(source, policy, change, valid, cost)` for each policy. The validator receives the original and proposed values so it can compare protected fields. Cost runs only for a valid proposal.
2. Inspect the individual results. `Rejected` means a constraint failed. `NegativeCost` means the score was outside the supported nonnegative range. Use `error_message` to display a conflict.
3. Pass trials for the same source to `cheapest(trials)`. It skips failures, keeps the first minimum and returns `None` if every trial failed.
4. Call `apply(current, plan, same, valid)` to get the replacement value. A changed source produces `Stale`. The validator runs again before acceptance.

Inspect validated plans with `policy()`, `original()`, `proposed()` and `cost()`. To change a candidate or its cost, create a new proposal. Include a revision in your equality check if a change followed by a reversal must invalidate older plans. Keep callbacks side-effect free and perform any write under the owner's concurrency rules.

The benchmark validates and prices one candidate.

## Run from the ecosystem checkout

```sh
hew run repair/examples/demo.hew
hew test repair
hew bench repair/benches/cost.hew
```

For a local consumer outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same import.
