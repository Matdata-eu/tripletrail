- A small gzip or zip file sent to `/repositories/{id}/statements` can no longer fill the
  server's memory: without `--max-upload` it may unpack to 256 MiB, or to 100 times its size if
  that is more, and gets a 413 past that. The same now holds for a body sent with
  `Content-Encoding: gzip`, which could unpack to 1 GiB. Set `--max-upload` for files that unpack
  to more.
- A CSV file or a sheet with very many columns is read in a moment, where 100,000 columns took
  ten seconds and more. A header that names thousands of columns alike is refused with the reason.
- The Import page's endpoint refuses a file over the largest size it says it takes (256 MiB)
  also when `--max-body` is higher.
