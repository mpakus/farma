# Archive reader fixtures

These small archives contain synthetic test data. The readable samples include an empty directory at `folder/empty`, a Unicode filename at `folder/雪.txt` with the line `Farma archive reader fixture` repeated 17 times, and an unselected `other.txt`. Comparing the extracted bytes against these literals keeps the expected output independent of the decoder.

| Files | Writer and settings |
| --- | --- |
| `sample.7z` | macOS bsdtar, `--format 7zip -cf`, with `folder` and `other.txt` |
| `sample.rar`, `legacy.rar` | RARLAB RAR 7.23 (RAR5) and 6.24 (`-ma4`) respectively, with the same two inputs |
| `encrypted.rar`, `encrypted-headers.rar` | RAR 7.23 with `-pfixture` for file encryption or `-hpfixture` for header encryption |
| `encrypted.7z` | Debian 7-Zip with `-pfixture -mhe=on` |
| `encrypted.zip` | Info-ZIP with `-P fixture` |
| `split-rar4.rar`, `split-rar5.rar` | First volumes from the corresponding RAR writers, with `-m0 -v1024b` and 2,500 bytes of input |

The terminal suite generates TAR.XZ and TAR.BZ2, including link entries, in a temporary directory. [Terminal and worker tests](../../pty_archive_formats.py)
