# Linux retained child spawn

The internal retained-child primitive is available on GNU/Linux for native
64-bit little-endian x86_64 and arm64 ELF executables. It enables no public task
runtime command, owner channel, writer, backend discovery or execution capability.
Darwin continues using its existing spawn implementation and descriptor policy.

The adapter pins a canonical no-follow executable descriptor, requires a regular
executable native ELF file and matches independently observed device/inode. It
pins a canonical cwd directory and uses that descriptor in child `fchdir`, rather
than changing the parent's cwd. The executable is selected through the actual
spawning thread's numeric `/proc/<tgid>/task/<tid>/fd/<fd>` pathname; that pathname
must refer to the held executable descriptor. The descriptor stays alive through
spawn. Path replacement cannot redirect it. In-place inode modification and
remounting the trusted deployment namespace are outside this guarantee. Scripts
and inaccessible parent proc descriptors refuse without a fallback.

A genuine procfs audit pins the thread's fd and fdinfo directories, witnesses
the numeric task through self/thread-self, and checks procfs on each evidence file. Descriptor-relative `openat2` rejects
symlinks and mount crossings while opening numeric thread directories and fdinfo
files. Only the separately validated executable descriptor link is followed. It bounds
inventory to 4096 descriptors and fdinfo to 4096 bytes, verifies strict numeric
names, stable descriptor metadata and strict stable flag evidence, and refuses all
nonstdio descriptors lacking CLOEXEC. GNU spawn file actions independently enforce
inheritance against concurrent changes: duplicate the three explicit stdio
sources, `fchdir` to the held cwd, then `closefrom(3)`. Sources are atomically
CLOEXEC and normalized above descriptor two, including when parent stdio is closed.
Signals use the existing all-default/empty-mask policy; process groups are fresh
unless explicitly inherited. No privilege attributes are changed.

The audit requires Linux 5.6 or later for `openat2`; unavailable or restricted
`openat2` refuses before spawn. The deployment controls the `/proc` mount and
executable namespace; in-place inode changes and remounts remain outside proof.
The direct libc boundary requires GNU libc 2.34 (`addclosefrom_np`; `addfchdir_np`
requires 2.29), and has no unsupported-libc fallback. Native structures are
initialized and destroyed with libc; no nix layout casts are used. Every returned
PID enters the existing sole-parent retained child, including post-spawn deadline,
identity, pipe-setup and native cleanup failures. Those failures never discard
wait custody or grant unknown signal authority. Dropping still closes pipes only.

Local macOS checks cannot establish Linux runtime qualification. Linux native
fixtures and actual hosted x86_64 results must be recorded separately. No live
user-state, ambient-grant or deployment qualification is implied.
