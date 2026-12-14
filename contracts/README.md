# hew.contracts

Write a function's preconditions and postconditions as ordinary expressions.
When a check fails, the error names the condition exactly as it appears in the
source, so the message points straight at the rule that was broken.

```hew
import hew.contracts;
import hew.contracts.{requires, ensures};

type Transfer {
    from: string;
    to: string;
    cents: i64;
}

enum TransferError {
    Invalid(string);
}

impl From<contracts.Violation> for TransferError {
    fn from(value: contracts.Violation) -> TransferError {
        TransferError.Invalid(f"{value}")
    }
}

fn debit(balance: i64, transfer: Transfer) -> i64 fails TransferError {
    requires!(transfer.cents > 0)?;
    requires!(transfer.from != transfer.to)?;
    requires!(balance >= transfer.cents)?;
    let next = balance - transfer.cents;
    ensures!(next < balance)?;
    next
}

fn attempt(balance: i64, transfer: Transfer) -> string {
    match debit(balance, transfer) {
        .Ok(next) => f"balance {next}",
        .Err(TransferError.Invalid(reason)) => reason,
    }
}

fn main() {
    println(attempt(500, Transfer { from: "ana", to: "ben", cents: 120 }));
    println(attempt(500, Transfer { from: "ana", to: "ana", cents: 120 }));
    println(attempt(50, Transfer { from: "ana", to: "ben", cents: 120 }));
}
```

The example prints:

```text
balance 380
precondition failed: transfer.from != transfer.to
precondition failed: balance >= transfer.cents
```

Import the macros by name. Each one evaluates its condition once and returns
`Result<(), Violation>`. Put `?` after it in a function that `fails` with
`Violation`, or with your own error type that implements
`From<contracts.Violation>`, as above. A failed check on its own does not panic.

| Call | Use it for |
| --- | --- |
| `requires!(expr)` | A condition the caller must meet before work starts |
| `ensures!(expr)` | A condition the result must meet before you return it |
| `invariant!(expr)` | A property that must hold throughout |
| `check(value, name, valid)` | Return the value, or an invariant violation with your name for the rule |
| `verify(ok, kind, condition)` | Build the same result with your own description |

A `Violation` has a `kind` (`Precondition`, `Postcondition` or `Invariant`)
and the `condition` text. It displays as `precondition failed: <condition>`.
The checks run at execution time and are never compiled out.

## Run from the ecosystem checkout

```sh
hew run contracts/examples/demo.hew
hew test contracts
hew bench contracts/benches/cost.hew
```

For a program outside this repository, use `hew run --pkg-path /path/to/ecosystem main.hew` with the same imports.
