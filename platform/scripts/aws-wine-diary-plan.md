# Wine Diary on AWS — can-run proof, mostly off (#5115 AC1)

Jeff reads this before the on-demand proof runs. Scope (Jeff 14:08): prove we CAN run the diary on
AWS, **mostly off**. Library stays live and is never touched — there is **no cut-over**. An AWS copy
runs **on demand** on a **test hostname** with a **copy of the data**: start the box, sign in, list
bottles, stop the box. Lift-and-shift of the existing diary (Jeff 12-11), not serverless.

## Server size
- EC2 **t4g.small** (ARM Graviton, 2 vCPU, 2 GB RAM), Amazon Linux 2023 (ARM build).
- **EBS gp3, 20 GB** volume holds the copied data; it persists while the box is stopped.
- The box is **stopped except during a test**. Reached over **SSM** (no SSH, no public front door),
  never the real diary front door.

## Monthly cost (mostly off)
| State | Basis | $/mo |
|-------|-------|------|
| Idle (box stopped — the normal state) | EBS gp3 20 GB $1.60 + S3 backup ~$0.20 | ~1.80 |
| Per on-demand test run | EC2 t4g.small $0.0168/hr x ~0.5 hr | ~0.01 |
| **Typical month (idle + a dozen tests)** | | **~$2** |
Far below an always-on server (~$15/mo); EC2 is billed only while a test runs. A `$10/mo` budget
alarm guards against a box left running.

## What runs, and how (on demand) — AC2
1. **Start** the stopped EC2 instance.
2. Its services come up on a **test hostname**: the diary API on **:3510** and the
   community-solid-server identity issuer (CSS sign-in) on **:3011**. The real diary keeps serving
   from Library untouched.
3. **Sign in** as a seeded test member and **list bottles** from the copied data.
4. **Stop** the instance. The EBS volume persists for the next test.
Deploy of the Linux build to the box is over **SSM (no SSH)**.

## Data copied for the test
- A **copy** of Library's data is placed on the box from the diary's own **nightly backup pair**
  (`wine-diary_<ts>.trig` — a consistent TriG export of the store, never a raw tar of the live
  RocksDB, per #5089 — plus a photos tar). The live store is single-writer and is never opened by
  the copy.
- One-way copy FOR the test (Library -> S3 -> the box). Library's live data is never moved or changed.

## Nightly backup + restore-check — AC3
The diary writes a nightly backup pair at 04:00. `aws-wine-diary-backup.sh backup` uploads the newest
pair to `s3://<bucket>/backups/<date>/`; `restore-check` pulls the latest dump, loads it into a scratch
embedded store, and asserts it restores with >=1 bottle. A missing night is red.

## Library stays live (no cut-over)
There is no cut-over, so there is nothing to roll back. Library's diary + sign-in run under the
`wine-diary` user's own launchd (`wine-diary-api-launch.sh`), are never stopped or repointed, and the
real front door never points at AWS. Ending a test is just **stop the AWS instance** — Library is
unaffected throughout.

## Scope of this card
AC1 (this plan), AC2 (the on-demand start -> sign-in -> list -> stop proof, which creates the bucket,
role, budget and EC2 instance on demand and stops the box after), and AC3 (nightly backup +
restore-check) are in #5115. The Infra-fold mapping (a `service-wine-diary-api` row and its Domain
`hosts` edges) was folded into **#5084** — it is chorus-model governance, out of this proof's scope.
