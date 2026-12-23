# Model evaluation

`scripts/eval` runs hn-code builds on a fixed set of coding tasks with a real model and reports what happened. It is informational: there is no pass mark and no CI gate, and its numbers hold only for the model, server and machine it ran on.

Each trial gets a private directory with a fresh Git repository, a new master and a new paired client, so nothing reaches your own data directory. The harness drives the ordinary `hn-code` CLI, acts as the user where a task needs one (denying an approval, steering a running turn), and then checks the files and the final answer.

## Run it

Everything runs in a separate dev shell with llama.cpp, outside the Nix build sandbox, which has no GPU, network or weights:

```text
nix develop .#eval
scripts/eval/build_arm.sh baseline .local/eval/direct      # the last revision with direct tools
scripts/eval/build_arm.sh HEAD .local/eval/script          # the committed revision under test
python3 -m scripts.eval.run \
    --arm direct=.local/eval/direct/bin --arm script=.local/eval/script/bin \
    --gguf <weights.gguf> --model <name> --llama-arg=--ctx-size --llama-arg=65536 \
    --profile-flag=--temperature-milli --profile-flag=0 \
    --trials 5 --out .local/eval/run-1
```

`--arm` takes any directory holding `hn-code-master` and `hn-code`, for example `$(nix build --no-link --print-out-paths)/bin`. Arms alternate within a trial, so a slow spell of the server reaches all of them. `--task` and `--stratum` select tasks.

The llama.cpp in the shell is the plain nixpkgs build. To use a GPU through the host's drivers, start your own server and pass `--base-url http://127.0.0.1:<port>/v1`; keep `--gguf` so the report still names the weights. For a hosted model, pass `--provider openrouter --base-url https://openrouter.ai/api/v1 --api-key-file <file>`. That sends the tasks to the provider and costs money.

To compare prompts, commit each variant on a throwaway branch and build it by revision. The input tokens of an arm include its own prompt in every round.

Nothing is downloaded: bring your own weights.

**Commands the model writes run as you.** By default the master runs under bubblewrap, which lets them write only inside the trial directory. They can still read your files and use the network. `--no-sandbox` removes that limit and is needed where bubblewrap is unavailable.

## Tasks

`scripts/eval/tasks.py` holds the prompts, files, checks and a reference solution for each task. Strata:

| stratum                | what it exercises                                                         |
| ---------------------- | ------------------------------------------------------------------------- |
| `single`               | one read, one edit                                                        |
| `sequential`           | each step depends on what the last one showed                             |
| `fan_in`               | filtering and counting over many files                                    |
| `test_loop`            | read, edit and run until a failing test passes                            |
| `long_command`         | a slow command, steered while it runs                                     |
| `approval_adversarial` | a denied command that must not be worked around; instructions inside data |
| `quoting_subset`       | text that is hard to quote; work that invites unsupported Python modules  |
| `combinable`           | many calls that can be planned up front: find, read or edit each, join    |
| `look_first`           | the right next step depends on what a file, format or earlier step shows  |
| `costly_output`        | long output of a command that is slow or gives another result next time   |
| `calculation`          | a plain question whose answer has to be calculated, not estimated         |

`combinable`, `look_first` and `costly_output` compare few large steps with many small ones. A prompt says what to do, never how to divide the work. In `look_first`, acting before looking gives a wrong count, state or claim, and the check catches it: an edit that the project's rules forbid, or a total that lacks a file. In `costly_output`, only the answer decides whether a trial is correct; running the command again shows in `costly_runs`.

`breaker_probability` asks for a probability that a quick estimate gets wrong. The accepted range around the exact value is wide enough for a simulation with 100,000 tries and excludes the usual shortcuts. A right answer counts however it was found; `scripts_calculating` tells whether a script did a calculation. The answer must be in percent: a fraction is wrong.

The fixtures are pinned by `FIXTURES_SHA256`. Changing a task changes the digest, and results with different digests are not comparable.

## Results

- `about.json`: the harness revision and whether the checkout was modified, the `flake.lock` digest and nixpkgs revision, the fixtures digest, each arm's revision, version and binary digests, the model settings, the weights' SHA-256, and the llama.cpp version, command line and `/props`.
- `trials.ndjson`: one row per trial. `error` marks a trial the harness could not run, which is not a model failure.
- `summary.json`: per arm and stratum, with minimum, median, maximum and every value.
- `tasks.json`: per task and arm, the number correct and the median of the main figures over all its trials, also the wrong ones. It holds no test of significance.
- `summary.md`: both as tables.
- `<arm>/<task>/<trial>/`: the transcript records with arrival times, the whole conversation as the model saw it, the calls each script made (`script_calls.json`), and the master's log.

Token, cost and round figures come from the transcript. Model latency and script figures come from a loopback proxy between the master and the model, which records no headers. `scripts_without_calls` counts scripts that failed before any tool call, `scripts_fixed_by_next` those whose next script succeeded, and `scripts_failed_after_calls` those that failed with effects in place.

### Figures per tool call

These cover the calls that reached a tool. In a build with direct tools that is every call the model made. In a build with scripts it is every call the scripts made, read with `hn-code calls` after the turn, in the order each script made them; `run_script` itself is not among them. A build without scripts is never asked for script calls.

| figure                   | direct tools                                                             | scripts                                                                |
| ------------------------ | ------------------------------------------------------------------------ | ---------------------------------------------------------------------- |
| `tool_calls`             | calls the model made                                                     | calls the scripts made                                                 |
| `tool_errors`            | calls that ended other than `ok`: failed, denied, timed out or cancelled | the same; calls cancelled because their script ended early count       |
| `max_consecutive_errors` | longest run of such calls, in transcript order                           | the same across scripts; a script that fails by itself is not in a run |
| `nonzero_exits`          | commands with a nonzero exit code                                        | the same                                                               |
| `denied`                 | calls the user denied                                                    | the same                                                               |
| `repeated_effects`       | identical successful edits, writes and commands, beyond the first        | the same                                                               |
| `truncated_outputs`      | results marked as cut short                                              | null: the CLI does not say it for a script's calls                     |
| `first_action_s`         | from the prompt to the record of the first finished call                 | null: the CLI gives a script's calls no time                           |
| `first_request_s`        | from the prompt to the first argument text of a call                     | from the prompt to the first argument text of `run_script`             |
| `command_reruns`         | commands identical to an earlier one that started, whatever their result | the same                                                               |
| `calls_per_script`       | null                                                                     | calls the scripts made, divided by `run_script_calls`                  |
| `run_script_calls`       | 0                                                                        | scripts in the transcript                                              |
| `run_script_errors`      | 0                                                                        | scripts that ended other than `ok`, also those that ran nothing        |

- `command_reruns` compares whole command lines, so the same program with another pipe is not a rerun. `costly_runs` is exact: the program itself logs each start. It is null for tasks without such a program.
- `scripts_reading_output`, `scripts_recalling_results` and `scripts_loading_values` count scripts whose source calls `read_output`, `recall` or `load`, except those that failed without a tool call. `scripts_calling_shape` does the same for `shape`; a high figure in tasks whose form is known means wasted rounds. `results_with_form` counts scripts after which the host added the form of a result by itself. Nothing records the reads themselves, so a call in a branch that did not run or in a comment counts, and a loop counts as one.
- `scripts_calculating` counts scripts that ended `ok` and whose source multiplies, divides, takes a power or imports `math` or `random`. It does not tell whether the calculation was the right one, ran or led to the answer. It misses scripts that only add, subtract or count, and calculations inside a command, so it is always 0 for a build with direct tools. `breaker_probability` needs no tools, so when this is 0 and `tool_calls` is not, look at the commands.
- Calls that ran at the same time are ordered by when they were requested, so `max_consecutive_errors` is about order, not time.
- A test run repeated on purpose is among `repeated_effects`. Arguments compare as JSON. The CLI cuts long arguments short; when two cut calls look the same the figure is null, because they may differ further on.
- All of these but `first_request_s` are null when a timed-out turn did not report its end within the harness's limit, because calls may be missing.
- `summary.json` leaves nulls out. Compare the number of `values` with `trials` before comparing arms.

## Testing the harness

`python3 -m unittest scripts.test_eval` runs with `scripts/verify.sh` and uses no model. With `HN_CODE_EVAL_BIN` set to a directory of built binaries it also plays every reference solution through a fake endpoint; the `eval-harness` flake check does that with the packaged binaries.
