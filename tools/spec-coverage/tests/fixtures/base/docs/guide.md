# Guide

The gate runs every check before a commit lands.

## Kinds

A change needs the kinds that apply:

- unit tests next to the code
- fuzz targets for every parser

Other notes follow here.

- benchmark results stay in the ledger

| Kind | Limit |
|---|---|
| pixel | at most 64 differing |
| glyph | at most 2 missing |

### Predicates

<table>
<tr>
<td> fn:Demo </td>
<td> takes one argument </td>
</tr>
</table>

## Limits

Hostile input never panics. Parsers return typed errors.
The depth limit is 128 levels.

```
# all tests
cargo test --workspace
```

See the ledger for numbers.
