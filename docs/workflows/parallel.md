# 4. Run parallel sidequests

Build a sales report and a returns report at the same time. Review each
change on its own. Finish sales first, then test returns against the combined
result before accepting it.

```mermaid
flowchart LR
    A[Original checkout] --> B[Sales]
    A --> C[Returns]
    B -->|Finish first| D[Origin with sales]
    D -->|Refresh returns| E[Test both reports]
    C --> E
    E -->|Finish returns| F[Origin with both]
```

## 1. Start both from the same commit

In a clean [practice repo](./local.md#start-a-practice-repo), keep the original
terminal for integration. Start two sidequests before changing either one.

```bash
# Origin
sd sidequest start sales
sd sidequest start returns
sd sidequest list
```

Open one terminal at each `path` in the list. Use the directory, not just
the name, to keep the changes separate.

```bash
# Sidequest: sales
echo "date,amount" > sales.csv
sd submit -d "Define the sales report"
```

```bash
# Sidequest: returns
echo "date,refund" > returns.csv
sd submit -d "Define the returns report"
```

## 2. Review both, then finish sales

```bash
# Origin
sd diff -s sales -v patch
sd diff -s returns -v patch
sd sidequest finish sales -n
```

Each diff should show just its own file. If sales is current, close its
terminal and finish it. Preview returns **after** the first finish.

```bash
# Origin
sd sidequest finish sales -d "Add the sales report"
sd sidequest finish returns -n
```

Expect `stale: true` for returns. Even though the files do not overlap,
the original checkout has advanced. A preview from before the first finish
is no longer current.

## 3. Test the combined result

```bash
# Origin
sd sidequest refresh returns
```

In the returns terminal, check that both files are present:

```bash
# Sidequest: returns
sd print sales.csv
sd print returns.csv
```

This is where you run your project's tests. If refresh stops for a conflict,
[resolve it in returns](./conflicts.md) first. Close the returns terminal
after testing.

```bash
# Origin
sd diff -s returns -v stat
sd sidequest finish returns -n
```

The diff should show only `returns.csv`. If the preview now shows
`stale: false` and the tests passed, finish the second sidequest:

```bash
# Origin
sd sidequest finish returns -d "Add the returns report"
sd history -m 2
sd sidequest list
```

Both files are now in the origin, with one commit per report.
The list can keep `finished` records for later review. Neither sidequest
should remain `active`.
Avoid a batch finish when you need to test between changes.

[All workflows](../../README.md#development-workflows) | [Coordinate multiple workers](../MULTI-AGENT.md)
