Read a text file from disk and return it with line numbers.

- `path`: file to read (relative to the working directory, or absolute).
- `offset` / `limit`: read a slice of lines instead of the whole file.

Prefer a small `limit` over reading huge files. The output ends with a hint when there are more lines.
