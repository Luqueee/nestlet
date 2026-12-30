## 1. Fix

- [x] 1.1 Discard input after the process closed its pipe, in the Linux agent
- [x] 1.2 Keep reading events after the host closed the input, in the CLI
- [x] 1.3 Tests: `a_process_that_closes_its_input_keeps_running_and_its_exit` (agent, fails without the change) and two commands in the real-VM CLI case

## 2. Evidence

- [x] 2.1 Real machine on Linux x86-64 with the 0.7.15 guest images: 60 runs of `exit 3`, `head -c 5; exit 3` and `exec <&-; sleep .1; echo end; exit 3` with 20 MB of input, all with exit code 3 and their whole output
