# Checkout · 结算与免运费

[`checkout.fox`](checkout.fox) computes a total. [`free_shipping.fox`](free_shipping.fox) waives shipping on orders of 100 or more by patching one call inside `total`. The patch reads `host.subtotal` from the enclosing function. Below the threshold, it calls `next(items)`.

[中文入门](../../README.md) · [English guide](../../README.en.md) · [版本兼容性](../../docs/src/evolution.md)

## Run from the repository root

```sh
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-compiler/target}"
cargo build --locked --release --manifest-path compiler/Cargo.toml --bin fauxc

"$CARGO_TARGET_DIR/release/fauxc" run examples/checkout/checkout.fox \
  --call checkout.main --frames 0
"$CARGO_TARGET_DIR/release/fauxc" run examples/checkout/checkout.fox \
  --mod examples/checkout/free_shipping.fox --call checkout.main --frames 0
```

The example calls `total(100, 2)`. Try changing the expression in `main`.

| Call | Original | With free shipping |
| --- | ---: | ---: |
| `total(99, 2)` | 105 | 105 |
| `total(100, 2)` | 106 | 100 |
| `total(101, 2)` | 107 | 101 |
| `shipping(2)` | 6 | 6 |

## Check an upgrade

Build the loader next to `fauxc` and run the checks with Python 3.

```sh
cargo build --locked --release --manifest-path pipeline/Cargo.toml --bin faux-pipeline --target-dir "${CARGO_TARGET_DIR:-compiler/target}"
python3 examples/checkout/check.py
```

[`check.py`](check.py) runs the four cases above and checks the original extension against two edits in a temporary directory.

- **Raise the base fee from 4 to 5.** The call still exists. The extension composes, and a two-item order with a subtotal of 99 now costs 106.
- **Inline the original formula into `total`.** The unpatched example still returns 106. The compatibility report identifies the missing call in `checkout::total`.

The check reads the JSON report from `fauxc compat`. A successful exit alone means the tool produced a report.
