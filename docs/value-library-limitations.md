# Compiler constraints for value libraries

Verified on Linux x86-64 with Hew `0.13.1` (release commit `dc0bf27290ac`), matching the ecosystem pin in `toolchain.env`.

## Method visibility

Hew 0.13.1 checks method visibility across module boundaries. The original 0.10 development build allowed callers to use unmarked inherent methods. The public APIs now declare `pub fn` explicitly. Checks include external examples and tests because checking the defining module alone misses inaccessible methods.

## Ownership of records containing callbacks

In `hew.lenses` and `hew.bidirectional` the component records own function values. Hew requires the constructor to take a stored callback by `consume`. A borrowed callback cannot be transferred into the result. The compiler reports `E_OWN_CONSUME_BORROWED` for that attempt.

A second constraint arises when composing two lenses. This attempted implementation needs both callbacks to capture the same two lens records.

```hew
// Rejected inside the lenses module
fn compose_attempt<S, A, B>(consume outer: Lens<S, A>, consume inner: Lens<A, B>) -> Lens<S, B> {
    focus(
        |s: S| inner.get(outer.get(s)),
        |s: S, b: B| outer.put(s, inner.put(outer.get(s), b))
    )
}
```

The compiler reports `E_CLOSURE_MOVE_REQUIRED` because a capture has no independent snapshot operation. Using `move` would transfer ownership into the first closure and leave no second owner. This is an ownership restriction, with no evidence of a compiler defect.

The shipped `Nested` and `Chain` records own each component once and borrow it from their methods. As a consequence, `compose` accepts two base values. Its result cannot be passed directly into another call to `compose`. For deeper compositions, write named accessors or conversion functions for the combined segment.

The same ownership rule applies to the stored validator in `std.machine.plan.track`. The owner takes the validator by `consume`. No compiler changes or foreign code are required.

## API spelling

The parser reserves `select` and interprets a call named `after` in expression position as removed deadline syntax. The packages use `choices.choose` and the parameter `post` in `contracts.transform`. These are naming constraints only.
