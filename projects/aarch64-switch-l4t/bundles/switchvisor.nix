# The Switchvisor repository's scarlet bundle: its control CLI.
s:
[
  { kind = "copy"; source = "${s.packages.swvctl}/bin/swvctl"; to = "/bin/swvctl"; }
]
