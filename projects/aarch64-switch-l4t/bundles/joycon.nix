# The Joy-Con daemon and its stemd service.
s:
[
  { kind = "copy"; source = "${s.packages.joycond}/bin/joycond"; to = "/bin/joycond"; }
  {
    kind = "copy";
    source = s.root + "/userspace/joycond/stemd.toml";
    to = "/etc/stemd.d/services/21-joycond.toml";
  }
]
