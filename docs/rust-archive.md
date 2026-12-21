# Historical CW replay

## Inputs

The [RBN archive](https://reversebeacon.net/raw_data/#202612) provides daily zipped CSV files. The inputs here cover both complete UTC weekends. They include CW on all bands, independent of contest participation. Each weekend starts with empty state. The clock moves with the original second and preserves CSV order within each second and across midnight. The test reconstructs DX lines from the CSV with minute stamps. It cannot reproduce the timing of the separate station, human DX Spider or GoCluster feeds.

| Day | SHA-256 of archive |
| --- | --- |
| [2026-11-28](https://data.reversebeacon.net/rbn_history/20261128.zip) | 6ded0d40bde903741ea2d1635f138305d7c02874e4f3bae7b0be5aa4d498aedf |
| [2026-11-29](https://data.reversebeacon.net/rbn_history/20261129.zip) | fa40aee7834a05890a426cee6fdc4b78d910826c41878b6addc438ccd8a03c63 |
| [2026-12-19](https://data.reversebeacon.net/rbn_history/20261219.zip) | 2eda94282d8ed5ddd9398b5cae5042fae25f27c2ae9b50acacc755b5319c8d84 |
| [2026-12-20](https://data.reversebeacon.net/rbn_history/20261220.zip) | dbbcb5184cdd90de953fc6793511a1c1b4a3eb7ba4ddf478dad1abe373da91ce |

The oracle processes every input through the original Python SpotProcessor. Each decision trace records the reason, frequency basis, hold flag and exact application output, one record per input. The Python side has no evaluation object for bypass or rejection, so the trace uses pass or rejected in those cases. The separate comparison of events captured in Python tests also covers local holds, resets, movement, callsign, support, candidate, occupant and evaluated frequency.

## Results

| Weekend | Input CW | Parsed | Selected | Suppressed repeats | Conflict holds | Other contest holds | Moves |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Nov 28–29 | 15,941,036 | 15,939,476 | 686,715 | 14,100,994 | 772,029 | 379,738 | 18,744 |
| Dec 19–20 | 3,485,169 | 3,484,057 | 151,529 | 3,105,162 | 109,702 | 117,664 | 3,948 |

Selected counts include moves. The 1,560 November and 1,112 December unparsed lines passed through unchanged. Holds describe individual observations. A later report may qualify the same station. These totals measure consistency with the Python policy and cannot establish a false-positive rate without independent ground truth.

The complete traces matched byte for byte across 19,426,205 inputs. Every counter emitted by the reference matched its Rust counterpart. The independently generated November input files were also identical. The comparisons used cmp on complete files. A separate December run with streaming comparison and event inspection also passed.

| Weekend | Python seconds | Rust seconds | Relative elapsed speed |
| --- | ---: | ---: | ---: |
| Nov 28–29 | 2,184.675 | 293.158 | 7.45× |
| Dec 19–20 | 430.950 | 54.099 | 7.97× |

These are unpaced end-to-end trace generation times including file or pipe I/O. Other local tests ran concurrently. The comparison uses the reviewed engine with the same original timestamps, input order and emitted trace format. The separate December streaming comparison, including diagnostic extraction, ran at 44,481 reports/s with a processing p99 of 126 microseconds.

## 9A incidents

The following decisions use the entire weekend's preceding evidence. Frequencies are the original input kHz. Strength is the coherent incumbent group. Votes are independent challenger receivers and the threshold at this observation.

| UTC | kHz | Report | Incumbent | Strength | Votes | Outcome |
| --- | ---: | --- | --- | ---: | ---: | --- |
| Dec 19 14:50:22 | 14013 | F6DCQ | S53M | 26 | 2/4 | Held |
| Dec 19 15:44:45 | 21043 | S5JM | S53M | 5 | 1/3 | Held |
| Dec 19 20:48:44 | 7034.1 | WA3AER | S53M | 35 | 2/5 | Held |
| Dec 19 23:10:23 | 3501 | PC3M | S53M | 60 | 2/5 | Held |
| Dec 20 02:48:19 | 7049.2 | WC2L | S53M | 7 | 2/3 | Held |
| Dec 20 02:59:56 | 7047.8 | S5YM | S53M | 21 | 2/4 | Held |
| Dec 20 06:08:32 | 7030 | TK0C | ES9C | 59 | 2/5 | Held |
| Dec 20 06:12:26 | 3538.1 | TK0C | ES9C | 5 | 1/2 | Held |
| Dec 20 08:18:16 | 14014.6 | S53ME | S53M | 50 | 2/5 | Held |
| Dec 20 10:36:55 | 14005.7 | S53O | S53M | 8 | 2/3 | Held |
| Dec 20 11:34:01 | 14012 | S53R | — | — | — | Selected as S53R |
| Dec 20 12:38:50 | 7036.4 | S5YM | S53M | 15 | 1/3 | Held |

Both TK0C reports lacked enough independent evidence to displace ES9C. The second had a quiet incumbent so the requirement fell to two. The S53R report from CT1EYQ was selected under its own callsign. A separate native regression models S53R starting CQ after 80 seconds of quiet and S53M later returning. The filter does not automatically rename a challenger to the previous occupant.

## Reproduce

Place the four archives under .replay with their full date filenames or adjust these paths. Files in .replay are ignored. Comparison stops at the first discrepancy and also rejects different trace lengths.

    mkdir -p .replay
    python3 replay_reference.py .replay/20261128.zip .replay/20261129.zip > .replay/nov.tsv
    python3 replay_reference.py .replay/20261219.zip .replay/20261220.zip > .replay/dec.tsv
    python3 replay_reference.py < .replay/nov.tsv > .replay/nov.pyout
    python3 replay_reference.py < .replay/dec.tsv > .replay/dec.pyout
    target/release/replay --compare .replay/nov.pyout --quiet < .replay/nov.tsv
    target/release/replay --compare .replay/dec.pyout --quiet --inspect 1797746912 --inspect 1797747146 --inspect 1797766441 < .replay/dec.tsv
    target/release/spot-collector-bench 10000 --pace 5 --dataset .replay/nov.tsv --duration 60

The last command exercises TCP with compressed pacing and fresh minute stamps. The positional fixed rate is ignored in pace mode. For an engine-only throughput test use replay --quiet with no --compare. To save a trace for cmp, omit --quiet and redirect standard output. Inspect lines and timing go to standard error.
