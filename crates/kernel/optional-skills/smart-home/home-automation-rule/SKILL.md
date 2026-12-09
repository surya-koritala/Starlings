---
name: home-automation-rule
description: Design a home automation rule with trigger, conditions, actions and safe failure, then test it.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, edit_file, run_command]
---

# Home automation rule

Write an automation for the user's home system that does what they intend, fails safely, and is tested before it is left running.

## Procedure

1. Ask the user with `ask_user` which home system or hub they use, how rules are defined there (a configuration file or an interface), and what they want to happen in their own words.
2. Find the exact device and entity names and their possible states from the system's configuration with `read_file` and `grep`, or from its read-only status command or endpoint.
3. Read the system's own documentation for the rule format with `web_fetch`, for the version the user runs.
4. Write the rule as trigger, conditions and actions. The trigger is one event; conditions limit when it applies (time, presence, mode); actions name the device and the target state.
5. Add the opposite path: what turns the thing off again or restores the earlier state, and after how long.
6. Decide failure behaviour: what happens when a sensor is unavailable, the hub restarts mid-rule or the network is down. Default to the safe state for that device.
7. Guard against loops and rapid switching: add a minimum time between runs, and make sure the rule's own action cannot retrigger it.
8. Check for conflicts with existing rules that control the same device with `grep`.
9. Show the user the complete rule in plain words and in the system's format, and get approval with `ask_user` before changing the live system.
10. Back up the current configuration, add the rule with `edit_file` or `write_file`, and run the system's configuration check through `run_command` before reloading.
11. Test with the user present: fire the trigger, watch each action, then test the off path and one failure case. Tell the user how to disable the rule.

## Pitfalls

- Never automate locks, garage doors, alarms, heaters, ovens or anything that can injure or let someone in without the user's explicit decision and a manual override — a wrong trigger there is a safety incident.
- Do not change the live configuration without a backup and approval — a broken configuration can stop every automation in the home.
- Do not let safety depend on the cloud or the network — those are the parts that fail.
- Keep credentials and tokens for the hub out of rule files and logs — they control physical devices.
- Avoid rules that act on a single sensor reading — one bad reading should not trigger an action.
- Consider everyone in the home — a rule convenient for one person can lock out or disturb another.
