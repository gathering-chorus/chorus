# Wine Diary on AWS — can-run proof, mostly off (#5115 AC1)

Jeff reads this before anything is created in AWS. This card makes NO AWS changes — plan only.
Scope (Jeff 14:08): prove we CAN run the diary on AWS, **mostly off**. Library stays live and is
never touched — there is **no cut-over**. An AWS copy runs **on demand** on a **test hostname** with
a **copy of the data**: start the box, sign in, list bottles, stop the box. Lift-and-shift of the
existing diary (Jeff 12-11), not serverless.

## Server size
- EC2 **t4g.small** (ARM Graviton, 2 vCPU, 2 GB RAM), Amazon Linux 2023 (ARM build).
- **EBS gp3, 20 GB** volume holds the copied data; it persists while the box is stopped.
- The box is **stopped except during a test**. Reached on a test hostname (its own `cloudflared`
  tunnel or an SSM port-forward), never the real diary front door.

## Monthly cost (mostly off)
| State | Basis | $/mo |
|-------|-------|------|
| Idle (box stopped — the normal state) | EBS gp3 20 GB $1.60 + S3 snapshot ~$0.20 | ~1.80 |
| Per on-demand test run | EC2 t4g.small $0.0168/hr x ~0.5 hr | ~0.01 |
| **Typical month (idle + a dozen tests)** | | **~$2** |
Far below an always-on server (~$15/mo); EC2 is billed only while a test runs.

## What runs, and how (on demand)
1. **Start** the stopped EC2 instance.
2. Its three services come up: diary API (:3510), CSS sign-in (:3001), invite gate (:3011), on a
   **test hostname** — the real diary keeps serving from Library untouched.
3. **Sign in** with a test account and **list bottles** from the copied data.
4. **Stop** the instance. The EBS volume persists for the next test.
Deploy path for the Linux build to the box is over **SSM (no SSH)**.

## Data copied for the test
- A **copy** of Library's data is placed on the box: `wine-diary-api dump` (a consistent **TriG**
  export of the store — never a raw tar of the live RocksDB, per #5089) plus a **photos** tar.
- One-way copy FOR the test (Library -> S3 -> the box). Library's live data is never moved or changed.

## Library stays live (no cut-over)
There is no cut-over, so there is nothing to roll back. Library's diary + sign-in run under the
`wine-diary` user's own launchd (`wine-diary-api-launch.sh`), are never stopped or repointed, and the
real front door never points at AWS. Ending a test is just **stop the AWS instance** — Library is
unaffected throughout.

## Not in this card
No AWS resources are created here. Provisioning, the Linux build, the deploy path, and the live
on-demand start -> sign-in -> list -> stop proof are AC2 and its follow-on cards (one repo per card).
