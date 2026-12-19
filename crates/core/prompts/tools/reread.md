Restore a pruned tool output by id.

Old tool outputs are sometimes replaced by a stub like `[pruned #r7 · ...]`. Call `reread` with that id to put the original content back at its original position. The restored text is the output as of the original call; if you need the current state of a file, re-run the original tool instead.
