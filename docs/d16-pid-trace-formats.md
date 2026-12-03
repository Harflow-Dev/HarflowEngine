# D16 PID trace format evidence

The calibration parser is observational test support. Parsing a candidate does
not qualify the installed tracer, establish complete delivery, authorize a live
run, or change the independent `fault_trace.py` scorer.

## Evidence levels

- **Retained write observation:** the retained
  `fs-usage-calibration-uid503.json` has SHA-256
  `74efaf68ca6c50297d53b0bf55a4030432c0fff67970f472c99691dbdd632641`.
  Its three filesystem-filtered write rows support only their retained write
  grammar. This is not an unfiltered trace capture.
- **Source candidate:** Apple's public `system_cmds-1042.120.1`, commit
  `15832a892bdd86cf3e3f2fde9265142f714437c8`,
  [fs_usage/fs_usage.c](https://github.com/apple-oss-distributions/system_cmds/blob/15832a892bdd86cf3e3f2fde9265142f714437c8/fs_usage/fs_usage.c),
  SHA-256 `a8a03a9cd1375740249ed513150ab6e78c8f791efd2186fe521ed59a6d052c81`
  (3974 lines), supplies printer evidence. This file was fetched and its digest
  checked. It is an older public source version, not proof of installed behavior.
- **Installed unfiltered qualification: pending.** The recorded installed
  `/usr/bin/fs_usage` identifies system_cmds 1042.160.2, with SHA-256
  `d13fc7a0b33d90cc6b7d6b2fcc544a296d7fe54da2ef98269169d7cb5f333f8d`.
  That differing version cannot inherit source qualification.

## Open candidate grammar

`print_open` (source lines 1621–1655) prints successful opens as `F=fd`, a
parenthesized fifteen-position mode, then a pathname. Access positions are
`RW`, `R_`, or `_W`. The remaining positions permit exactly
`[C_][A_][T_][E_][N_][_lL][F_][S_][V_][X_][f_][B_][U_]`.
The parser admits this bounded optional mode and preserves the archived synthetic
`F=fd /path` form. It exposes `open_mode` and marks mode-bearing rows with
`format_basis=source_candidate`. Invalid positions, lengths, trailing operands
and errors remain refused. Whitespace-containing paths remain unsupported.

Literal source-derived fixture examples (not live observations):

```text
12:00:00.000001 open F=7 (R_______F__X___) /tmp/ready 0.000001 helper.123
12:00:00.000002 open F=8 (RW______F__X___) /tmp/target 0.000001 helper.123
```

The final decimal suffix is a **thread ID**, not PID: source line 2961 prints
`command_name.threadid`. The parser validates its numeric bound but grants no
process identity from it. Tracer selection and process binding remain separate.

## Other visibility and limits

The `FMT_FCNTL` printer (2020–2357) prints the input FD and command names:
`DUPFD` (2032), `SETLK` (2064), and `FULLFSYNC` (2116). Their success forms
match existing candidate discriminator grammar; absent command discriminators
are not a source-established blocker. `DUPFD` does not print the returned new FD
in this branch. It therefore cannot establish the new descriptor mapping or
replace independent evidence of that mapping.

Physical disk operations include `WrData`, `WrMeta`, `RdData`, `RdMeta`, `PgIn`
and `PgOut` (3800 onward), with bracketed flags and disk-block, byte-count and
device operands (`FMT_DISKIO`, 1899 onward). `PAGE_IN` uses a framework/address
form (`FMT_PGIN`, 1825 onward). They are not syscall write or descriptor evidence.
The six closed physical-operation names admit only successful source candidates:
`name[flags] D=0xblock B=0xbytes /dev/diskname`, optionally followed by one
absolute pathname and the validated duration/thread suffix. Flags follow
`[AS]N?(T[1-9]?U?)?P?` (3838–3870). Blocks have 8–16 hex digits (the source's
minimum-width-eight formatter); block and byte values must fit signed 63-bit
bounds. The selected command does not request the source's `BC:` variant, so
that variant remains refused. Errors, FD operands, additional tokens, unknown
names and malformed flags remain refused. A candidate with a relevant pathname
or device remains ambiguous; only a fully parsed unrelated candidate may be
classified unrelated. `PAGE_IN` remains unqualified. These candidates do not
turn disk byte counts into syscall bytes or descriptor authority.

Literal source-derived physical fixture (not a live observation):

```text
12:00:00.000001 WrData[ANT2UP] D=0x00000012 B=0x1000 /dev/disk3 /tmp/unrelated 0.000001 helper.123
```

Unknown rows, apparent FD/path collisions and errors must never become blanket
ignored noise. Readiness and feasibility continue to refuse unqualified rows.

Pure tests should cover the two literal open examples, malformed flag positions,
length/access combinations, archived forms, command discriminators and unknown
I/O refusal. Passing these tests proves only parser behavior. Installed
unfiltered rows and tracer delivery/binding need separate qualification before
any live acceptance claim.
