// The two functions of the Rust static library (embedding/ios-smoke/src/lib.rs).
#ifndef GUION_SMOKE_H
#define GUION_SMOKE_H

char *guion_smoke_run(const char *bundle_dir, const char *work_dir);
void guion_smoke_free(char *report);

#endif
