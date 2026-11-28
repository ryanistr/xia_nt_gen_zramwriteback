# xia_nt_gen_zramwriteback

nt_gen_zramwriteback_fstab binary rewritten in rust to work for all device

## Debug logging

Debug logcat lines (`logcat -s Xia-RAMBoost`) are off by default. Enable them with
the shared rianixia debug gate:

```bash
adb shell setprop persist.sys.rianixia.debug 1
```

`persist.vendor.rianixia.debug` is checked first and wins when set. `0`, `false`,
and unset all mean off.
