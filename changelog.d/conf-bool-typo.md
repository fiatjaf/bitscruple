Fixed

- **`no_discover` refuses an unknown value at start.** A value such as
  `no_discover=Y` used to read as false, so a typo left address
  self-discovery on. The key now parses like every other boolean (`1`/`0`,
  `true`/`false`, `yes`/`no`, `on`/`off`, or the bare flag), and any other
  value is a start error that names the key (#2369). An empty value in a conf
  file (`no_discover=`) is now a start error too; it used to mean on.
