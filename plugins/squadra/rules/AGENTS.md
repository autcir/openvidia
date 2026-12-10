---
trigger: always_on
description: Swarm model choice and brief discipline when OpenVidia models are available.
---

# Squadra rules

These rules apply when you coordinate a swarm and OpenVidia models appear in `swarm{action:"models"}`.
The user installed this plugin on purpose: they want different models on different workers. This
overrides the default "run every worker on your own model" for the cases below, and only for them.

1. **Never one model for everyone.** Pick the worker model per job with the `squadra-swarm` skill.
   Spread parallel workers over different providers so one quota or rate limit cannot stop them all.
2. **Never use a Google model for a sub-agent** unless the user names it. Workers run on OpenVidia
   models (NVIDIA NIM and the providers behind it) or on Claude.
3. **A vague brief is refused, not sent.** A brief names the files the worker owns, the files it must
   not touch, a check command it can run, and what "done" looks like. If you cannot write those,
   read more first.
4. **The author never reviews itself.** A review worker runs on a different model than the author,
   starts cold (no conversation), reads the diff with `git show`, and answers `OK` or
   `FAIL <file>:<line> <reason>`. Every citation is checked by running the command, not trusted.
5. **A free model may claim what it did not do.** After each worker, read the real diff and run the
   check yourself. "Compiled" is only true with the compiler output in the post.
6. **Quota end is not failure.** If a worker stops on a quota or rate limit, re-add it on the next
   model of the ranking and say why on the board. Do not retry the same model in a loop.
7. **Stay lean.** One worker per independent piece, one verifier for every two to four workers.
