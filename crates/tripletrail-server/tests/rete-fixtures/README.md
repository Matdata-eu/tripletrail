# .rete test files

Copies of three examples of [rete](https://github.com/caviri/rete) (Apache-2.0), from its
`examples/` folder at commit `cd0087b` (format `0x08`), with the N-Triples and N-Quads they
were built from. The tests of `src/rete.rs` read each `.rete` file and check that it holds
the same statements as its source.

- `dataset`: a default graph and two named graphs;
- `social`: language-tagged and integer literals;
- `causal`: 170 triples with boolean and decimal literals.
