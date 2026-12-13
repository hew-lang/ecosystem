# hew.contracts

```hew
import hew.contracts;
import hew.contracts.{requires};

fn positive(x: i64) -> bool {
    x > 0
}

fn even(x: i64) -> bool {
    x % 2 == 0
}

fn main() {
    let n = 6;
    assert(contracts.both(n, positive, even));
    assert(requires!(n > 0).is_ok());
    let checked = contracts.check(n, "positive", positive).expect("invalid");
    println(checked);
}
```

The example prints `6`. Import the macros by name. Each evaluates its condition once, keeps its canonical source spelling and returns `Result<(), Violation>`. Handle the result to enforce a contract. A false condition by itself does not panic.

| Call | Behavior |
| --- | --- |
| `requires!(expr)` | Check a precondition before work starts |
| `ensures!(expr)` | Check a postcondition on the result |
| `invariant!(expr)` | Check a property that should remain true |
| `verify(ok, kind, condition)` | Build the same result with a caller-supplied description |
| `check(value, name, valid)` | Return the value or a named invariant violation |
| `both(value, first, second)` | Skip the second predicate if the first fails |
| `transform(value, name, before, change, post)` | Run the change only on valid input and check the old and new values together |

Match `error.kind` to distinguish `Precondition`, `Postcondition` and `Invariant`. Use `error.condition` for diagnostics. These checks run at execution time. A rejected output cannot undo side effects inside a callback.

The benchmark composes two integer predicates.

## Run from the ecosystem checkout

```sh
hew run contracts/examples/demo.hew
hew test contracts
hew bench contracts/benches/cost.hew
```

For a local consumer outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same import.
