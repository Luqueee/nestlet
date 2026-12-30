## 1. Fix

- [x] 1.1 Discard input after the process closed its pipe, in the Linux agent
- [x] 1.2 Keep reading events after the host closed the input, in the CLI
- [x] 1.3 Tests: `a_process_that_closes_its_input_keeps_running_and_its_exit` (agent, fails without the change) and two commands in the real-VM CLI case

## 2. Evidence

- [ ] 2.1 Real machine on Linux x86-64
