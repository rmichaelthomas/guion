# feat/xml-mime-encodings — baseline before any change

Commit: ab463cdaa842afc32d945eed237f76e6a72aaec6 (main, release 0.13.0). Machine: Apple M1 Pro, macOS 27.0.1. Taken 2026-12-11.

## cargo xtask outside-check (run 1)

```
hello world                      median       6.9 ms  (7 reps)
guion     5000 rows            median      38.9 ms
python    5000 rows            median      33.2 ms
  output byte-identical: True
guion   200000 rows            median     460.6 ms
python  200000 rows            median     340.1 ms
  output byte-identical: True
hello world: 6.9 ms against baseline 6.1 ms (+13.1%)
JSONL summary, 200000 rows, Guion: 460.6 ms against baseline 420.6 ms (+9.5%)
JSONL summary, 5000 rows, Guion: 38.9 ms against baseline 23.1 ms (+68.4%)
hello world: 6.9 ms against baseline 6.1 ms (+13.1%), over the 5% allowance
JSONL summary, 200000 rows, Guion: 460.6 ms against baseline 420.6 ms (+9.5%), over the 5% allowance
JSONL summary, 5000 rows, Guion: 38.9 ms against baseline 23.1 ms (+68.4%), over the 5% allowance
outside-check failed
```

## cargo xtask outside-check (run 2)

```
hello world                      median       8.2 ms  (7 reps)
guion     5000 rows            median      38.2 ms
python    5000 rows            median      36.7 ms
  output byte-identical: True
guion   200000 rows            median     460.4 ms
python  200000 rows            median     341.8 ms
  output byte-identical: True
hello world: 8.2 ms against baseline 6.1 ms (+34.4%)
JSONL summary, 200000 rows, Guion: 460.4 ms against baseline 420.6 ms (+9.5%)
JSONL summary, 5000 rows, Guion: 38.2 ms against baseline 23.1 ms (+65.4%)
hello world: 8.2 ms against baseline 6.1 ms (+34.4%), over the 5% allowance
JSONL summary, 200000 rows, Guion: 460.4 ms against baseline 420.6 ms (+9.5%), over the 5% allowance
JSONL summary, 5000 rows, Guion: 38.2 ms against baseline 23.1 ms (+65.4%), over the 5% allowance
outside-check failed
```

Both runs are over the 5% allowance on unchanged main; load average at the time was about 10 (see the size run below). This is the baseline the post-build runs are compared against.

## scripts/verify-vm-size.sh (measure, exit 0)

```
total attributed: 8184801 bytes in 4248 items
data segments: 2463637 (30.1%)
"function names" subsection: 433989 (5.3%)
code with no crate prefix (shims, table, elements, types): 94800 (1.2%)
code by crate (shallow bytes):
  guion_vm_core                      2945774  36.0%
  core                                403452   4.9%
  guion_regex                         219267   2.7%
  guion_unicode                       183826   2.2%
  guion_model                         165559   2.0%
  guion_crypto                        152238   1.9%
  p384                                132956   1.6%
  guion_json                           96293   1.2%
  guion_toml                           91458   1.1%
  alloc                                85502   1.0%
  ark_ec                               71925   0.9%
  ark_ff                               66907   0.8%
  guion_vm_wasm                        58092   0.7%
  ark_bls12_381                        56919   0.7%
  der                                  49510   0.6%
  num_bigint_dig                       44573   0.5%
  num_bigint                           43860   0.5%
  hashbrown                            42247   0.5%
  std                                  39360   0.5%
  x509_cert                            35542   0.4%
  curve25519_dalek                     32339   0.4%
  p256                                 23218   0.3%
  guion_bytes_search                   21594   0.3%
  compiler_builtins                    19888   0.2%
  primeorder                           19485   0.2%
load average before timing: 10:53  up 10 days, 21:14, 4 users, load averages: 10.39 9.65 7.10
{
  "equivalence": {
    "C0": {
      "equal": true,
      "differing": [],
      "cases": 74,
      "bytes": 8184801,
      "sha256": "7f2d795f5a71376e113ac0de1eb94dbde3d92b71020b7fd3e1b877d238a630ba"
    },
    "C1": {
      "equal": true,
      "differing": [],
      "cases": 74,
      "bytes": 7750822,
      "sha256": "797b7bce27550390b547a67a0dcb1720af9f3f78cfa9154a49c5633cf795f0c3"
    },
    "C2": {
      "equal": true,
      "differing": [],
      "cases": 74,
      "bytes": 6874842,
      "sha256": "baf4de0c63174933b412ce3b0f944fdbc621022a22c5c9cf81c2d715451abbee"
    },
    "C3": {
      "equal": true,
      "differing": [],
      "cases": 74,
      "bytes": 6410424,
      "sha256": "f4ba12ee51ed7214297f853d274942b9a4e56ace83d43da27859720d6104c742"
    },
    "C4": {
      "equal": true,
      "differing": [],
      "cases": 74,
      "bytes": 6938236,
      "sha256": "d1476fcccca643cda11132fdafa2d06e780c4754064c82e7aa5eb7b22be20524"
    },
    "C5": {
      "equal": true,
      "differing": [],
      "cases": 74,
      "bytes": 6892782,
      "sha256": "f58ec465152292eccf5e8850e09d5eee9c07c6af4bbfdbf3fa7837080583cf6d"
    },
    "C6": {
      "equal": true,
      "differing": [],
      "cases": 74,
      "bytes": 6021204,
      "sha256": "f29d862ce6c6b31b9b9495433d36f13b322de3fbf609ee9b23b07edf5262438a"
    },
    "C7": {
      "equal": true,
      "differing": [],
      "cases": 74,
      "bytes": 5591339,
      "sha256": "f07bac4c3db6380c951ce5f46bab26c253c849ce98aa03cf3b9c1dc715051df3"
    }
  }
}
```
