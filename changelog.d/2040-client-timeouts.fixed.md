- Python and JavaScript clients: a query timeout that passes during the answer is a timeout error
  (`TimeoutError`, or a `TripleTrailError` with `timedOut`). It was a network error. An answer that
  breaks off for another reason is a `RemoteError` or a `TripleTrailError` (#2040).
- Python: `RemoteDataset.load` uses `base_iri` for TriG and N-Quads too (#2041).
