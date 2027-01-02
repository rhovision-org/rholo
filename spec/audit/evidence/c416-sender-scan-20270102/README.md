# C416: the sender rule over every public block (2027-01-02)

`scan.py` reads every block the two public nodes serve over HTTPS and applies C416's rule: a highest
parent must name the sender with positive stake. Run as `scan.py testnet 1463` and
`scan.py playground 794`; the outputs are `testnet.json` and `playground.json`.

| network | heights | blocks | parents not served | refused |
|---|---|---|---|---|
| Testnet | 0–1463 | 3,262 | 0 | 0 |
| Playground | 0–794 | 795 | 0 | 0 |

Each network has had **one active set throughout**, so this shows that existing history stays valid. It
says nothing about a validator joining or leaving, which the tests named in C416 cover. The bonds and
stakes are the ones the node reports; the scan does not recompute them from state.
`block_hashes_sha256` is over the sorted block hashes, one per line, so a later read can confirm it saw
the same blocks.
