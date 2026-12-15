# Paired reach ($id)

Two actors reach across the gap and hold their palms together from 1.6 to 2.4 seconds.
The manifest sets hand offsets and the correction limit in meters. The audit measures
palm separation and foot drift in millimeters and local head rotations in degrees.

## Before

Copy this entire folder to a sibling folder. In the copy's manifest.toml, delete
the final `[scenes.nodes.paired_hands]` heading and everything below it. Keep both
clips and expectations.toml unchanged. Run this command from the copy.

```sh
backlot-cli audit . --expect expectations.toml --review before.html --matrix full --fps 60 --stage1-ik --format json
```

Expect a nonzero exit with E1009. Some builds miss the 20 mm palm limit and
others may show overlapping collision proxies. The audit still writes before.html.

## After

Run the same audit in the original folder with hand fitting enabled.

```sh
$audit
```

All 25 ordered build pairs should pass 11 checks each. Open after.html locally,
choose **Open reference** and select the copy's before.html. Compare pair 05
during the hold. Check that the palms meet while each foot drifts at most 5 mm
and all six head poses stay within 1 degree of their targets.
