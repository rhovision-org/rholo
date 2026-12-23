# Building a trust network

How to run a trust network on rholo with what the node already ships: the parts, what each one
guarantees, and the steps to build one on your own machine.

Trust starts with **one person or bot rating another**: *"I trust Ben, 4 out of 5"*. Nobody hands
it down. Personal trust grows into group trust, and group trust into the trust of an association of
groups. That is what [FreeTrust](https://github.com/rhovision-org/FreeTrust) calls the freedom to
trust. **The ratings are the same at every scale. Only the starting point grows.**

The worked example is [`trust_network.rho`](../../../examples/trust_network.rho). It needs no change
to the node.

## The parts

```text
  who is speaking        what they said             what it means            what you do with it
 ┌────────────────┐    ┌──────────────────┐    ┌───────────────────────┐    ┌──────────────────┐
 │ deployer id    │───▶│ ratings contract │───▶│ rho:gov:trustLevels   │───▶│ show it, or      │
 │ → REV address  │    │ (from, to, 1..5) │    │ (ratings, roots)      │    │ weigh a vote     │
 └────────────────┘    └──────────────────┘    └───────────────────────┘    └──────────────────┘
   the deploy's key      ordinary rholang         a node system process        rho:gov:tally, a UI
```

| Part | What it guarantees | What it does not |
|---|---|---|
| **Identity**: `rho:rev:address`, `"fromDeployerId"` | A rating is stored under the address of the key that signed the deploy. Anything that is not a deployer id gives `Nil` | That one person has one key. Proving who is behind a key is [BYOID](https://github.com/rhovision-org/BYOID)'s work |
| **Ratings**: the contract's one state cell | You can add, change and clear your own ratings, and nobody else's | Privacy. Contract state is public, and a cleared rating stays in the chain's history |
| **Rule**: [`rho:gov:trustLevels`](extensions.md#trustlevelsratings-admins-ret) | Every validator computes the same levels from the same ratings | That the ratings are genuine. It accepts any list, so take the list from a contract that checks the signer |
| **Use**: `rho:gov:tally`, or a page that shows the levels | A weighted result anyone can recompute | Permission. A level is an opinion about a person. Capabilities decide who may act |

## One rule at every scale

You choose the starting points, called roots. A root has level 5. A rating passes on the smaller of
the rating and **one less than the rater's own level**, and a person's level is the highest they
receive. So trust fades with distance and reaches at most four steps, and two strangers cannot lift
each other, because level 0 has nothing to pass on.

The example has five ratings: you trust Ben 2, Ada trusts Ben 4, Ben trusts Cy 4, Dot trusts a bot
called `scanner` 4, and `scanner` trusts Eve 4.

| Scale | Roots | You | Ada | Dot | Ben | Cy | scanner | Eve |
|---|---|---|---|---|---|---|---|---|
| **Personal** | you | 5 | 0 | 0 | 2 | 1 | 0 | 0 |
| **Group**: you and Ada | its members | 5 | 5 | 0 | 4 | 3 | 0 | 0 |
| **Association**: your group and Dot's | the members of its groups | 5 | 5 | 5 | 4 | 3 | 4 | 3 |

- **A bot is a key like any other.** Its ratings count only as far as someone trusts the bot. The
  node cannot tell a bot from a person, so say which it is where you show the ratings.
- **The node calls the roots `admins`**, after one common choice. It takes any list of ids. Using a
  group's members, as here, means no leader is needed for trust to begin. It also means that one
  member's rating is enough to raise someone to level 4 for the whole group.

## Who runs which network

A trust network can live on any rholo network. The
[network architecture](../contributor/network-architecture.md#selectable-execution-tiers) names three
tiers, and you choose which to use: standalone, community and Mainnet. These are the sizes a rating
can grow through, and the tier each one uses:

| Scale | Network | Tier | In rholo |
|---|---|---|---|
| **Personal** | Your own node, with you as its only user | Standalone | [Start one](../node/operating.md#start-a-node) |
| **Group, minimum** | One standalone and two observers | Community | The observers keep copies of the chain. Only the standalone makes blocks, so the group waits while it is down. An observer [can take over](../node/standalone-succession.md) if you still hold the validator key |
| **Group, recommended** *(proposal)* | Four validators, run by four members on four machines, plus an observer | Community | See below |
| **Group, as a shard** | A shard of a larger network | That network's | Each shard has [its own validators, genesis and state](../contributor/shard-lifecycle.md) |
| **Organizations and federations** | Several of these networks side by side | Any mix | Each keeps its own ratings. A call between them is a [signed deploy](../contributor/network-architecture.md#native-invocation) to the other network |

**Why four.** A block is final when *more than* two thirds of the stake agrees. With equal stakes,
two of three is not enough, so a group of three stops finalising when one member goes offline. With
four, finality pauses for a few blocks when one goes offline and then
[carries on without them](../node/consensus.md#finality--23-bonded-stake), and no member can finalise
alone. If two of the four go offline, it stops until one returns. This is a proposal
for groups to start from, not a rule the node enforces. [The public testnet](../node/testnet.md) also
runs four validators with equal stakes.

**Your own node, and everyone else's.** Your key gives the same address on every rholo network, so
you can rate people at home and [deploy to another network](../node/shard-invoke.md) with the same
identity. Name the other node when you deploy:

```sh
rnode --grpc-host <their-node> deploy --private-key-path rnode.key --shard-id /root \
  --phlo-limit 1000000 --phlo-price 1 --valid-after-block-number <their-height> my_trust.rho
```

The key file is the one `rnode keygen` makes. You need funds there to pay for the deploy. Ratings do not travel by themselves: each network has its
own copy of the contract, and you sign your ratings into each one that should count them.

**About a shard on mainnet.** A shard is created in a genesis ceremony, with its own validators.
rholo has no way to add one to a running network, and a parent shard's name gives the child neither
authority nor security. The project also makes no claim yet that rholo is ready for mainnet.

## Build it

You need Git, Docker and `openssl`. The steps use the [local devnet](../node/devnet.md), a private
chain on your own machine with throwaway keys. Never reuse those keys for anything of value.

**1. Build the node and start a chain.** The first build takes a while.

```sh
git clone https://github.com/rhovision-org/rholo.git && cd rholo
tools/devnet.sh build
tools/devnet.sh up --validators 1
```

**2. Deploy the example, then read the node's log.** A contract's `stdout` prints there, so give the
chain a few seconds to make a block.

```sh
tools/devnet.sh deploy trust_network.rho
docker logs devnet-bootstrap 2>&1 | grep -a '^\["\(trust network\|personal\|group\|association\)'
```

You should see the address of your new network, and the three views from the table above:

```text
["trust network installed", `rho:id:…`]
["personal trust", {"ada" : 0, "ben" : 2, "cy" : 1, "dot" : 0, "eve" : 0, "scanner" : 0, "you" : 5}]
["group trust", {"ada" : 5, "ben" : 4, "cy" : 3, "dot" : 0, "eve" : 0, "scanner" : 0, "you" : 5}]
["association trust", {"ada" : 5, "ben" : 4, "cy" : 3, "dot" : 5, "eve" : 3, "scanner" : 4, "you" : 5}]
```

**3. Rate someone.** The network you installed starts empty. Save this as `examples/my_trust.rho`,
with your own `rho:id:…` in the first line of the body. It rates `cy` 4, then reads the network from
your own starting point.

```rholang
new network, me, rated, view,
    lookup(`rho:registry:lookup`),
    deployerId(`rho:rchain:deployerId`),
    revAddress(`rho:rev:address`),
    stdout(`rho:io:stdout`)
in {
  lookup!(`rho:id:PASTE_YOURS_HERE`, *network) |
  revAddress!("fromDeployerId", *deployerId, *me) |
  for (@{"rate": rate, "levels": levels} <- network; @you <- me) {
    @rate!(*deployerId, "cy", 4, *rated) |
    for (@answer <- rated) {
      stdout!(answer) |
      @levels!([you], *view) |
      for (@seen <- view) { stdout!(["from me", seen]) }
    }
  }
}
```

```sh
tools/devnet.sh deploy my_trust.rho
docker logs devnet-bootstrap 2>&1 | grep -a '^("ok"\|^\["from me"'
```

```text
("ok", "11112VYA…", "cy", 4)
["from me", {"11112VYA…" : 5, "cy" : 4}]
```

A line can appear twice, because the node runs a deploy again when it checks the block. The first field
after `"ok"` is your address. You never typed it: the contract worked it out from the
key that signed. In a real network the person you rate is an address too, so that their own ratings
carry your trust onward.

**4. Read it as a group.** Change `[you]` to the list of your group's addresses and deploy again.
Nothing stored changes.

**5. Let a bot rate.** [`trust_bot.sh`](../../../examples/trust_bot.sh) runs any check you name. If the
check passes it rates the address 3, and if not it clears its rating. Give the bot its own key, and a
little devnet money to pay for its deploys.

```sh
(umask 077; openssl rand -hex 32 > ~/bot.hex)
export BOT_KEY=~/bot.hex
examples/trust_bot.sh address                          # the bot's address
tools/devnet.sh faucet <the bot's address>             # wait a few seconds
examples/trust_bot.sh rate <rho:id:…> <someone's address> curl -fsS https://example.org/health
docker logs devnet-bootstrap 2>&1 | grep -a '^\["bot"'
```

```text
["bot", ("ok", "<the bot's address>", "<someone's address>", 3)]
```

The bot's rating counts for nobody yet. Rate **the bot's address** yourself, as in step 3, and the
people it vouches for appear in your view at up to one level below the bot. Run the script on a timer to
keep its ratings current.

**6. Try the group networks.** Each `up` below starts a fresh practice network with every node on
your one machine, so it shows the shape and not the independence.

```sh
tools/devnet.sh down -v && tools/devnet.sh up --validators 1 --observers 2   # the minimum
tools/devnet.sh down -v && tools/devnet.sh up --validators 4 --observers 1   # the proposal
```

For a real group, each member runs a node with their own key, and all of them share the same genesis
files. [Creating a network](../node/validator-observer-setup.md#5-creating-a-network-the-genesis-master) covers
that. It starts with one founder holding more than two thirds of the stake, which is easier to set up.
Until the other members' stakes grow, that founder can finalise alone and the group stops without them.

**7. Tear down.** This deletes the practice chain.

```sh
tools/devnet.sh down -v
```

## Taking it to real people: where to look

| You want to | Go to |
|---|---|
| **Learn enough Rholang to change the contract** | [Sends and receives](../rholang/sends-receives.md), [object capabilities](../rholang/object-capabilities.md), [the name registry](../rholang/smart-contracts.md#the-name-registry) |
| **Rate people without writing code** | [rhogov](https://github.com/rhovision-org/rhogov/blob/main/docs/user-guide.md#6-trust), where each group's trust starts from its admins |
| **Try it without running a node** | [The public testnet](../node/testnet.md#connect) and its [faucet](../node/testnet.md#getting-rev--the-faucet) for test funds |
| **Get each person a key and an address** | [r-wallet](../node/testnet.md#use-it-from-r-wallet), or `rnode keygen` |
| **Check whose address it is** | [BYOID proof cards](https://github.com/rhovision-org/BYOID/blob/main/docs/rev-proofs.md), signed by both the address's key and the person's identity key |
| **Choose a machine** | [Hardware requirements](../node/validator-requirements.md), and [small operators and laptops](../node/operator-risk.md#5-small-operators-laptops-and-raspberry-pis) |
| **Start your group's network** | [Create the network](../node/validator-observer-setup.md#5-creating-a-network-the-genesis-master), then [open the firewall](../node/validator-observer-setup.md#3-network-and-firewall--accept-inbound-from-every-peer) |
| **Bring members in** | [Join as an observer](../node/validator-observer-setup.md#6-joining-a-running-chain-observer-first), then [become a validator](../node/validator-observer-setup.md#7-becoming-a-validator-live-admission) |
| **Show levels in an app** | [Read responses](../developer/building-apps.md#32-read-responses). `POST /api/v1/explore-deploy` calls `levels` with no key and no fee. It has no signer, so your app supplies the address to start from. Outside dev mode only an observer answers it, which is one more reason to run one |
| **Rate from an app or a bot** | [`trust_bot.sh`](../../../examples/trust_bot.sh) from step 5, and [deploy rholang](../developer/building-apps.md#31-deploy-rholang). Give each bot its own key, holding only the funds it needs |
| **Weigh a vote by trust** | [A delegated, trust-weighted vote](extensions.md#worked-example-a-delegated-trust-weighted-vote) and [multi-stakeholder governance](multi-stakeholder-governance.md) |
| **Use trust in a room, with no chain** | [quantum-os governance](https://github.com/rhovision-org/quantum-os/blob/main/Governance.md), and its [room agents](https://github.com/rhovision-org/quantum-os/blob/main/scripts/qos-cli/README.md) for bots |
| **Keep it running** | [Monitoring](../node/validator-observer-setup.md#8-monitoring), [restart and recovery](../node/validator-observer-setup.md#9-restart-upgrade-recovery), [updating](../node/updating.md) |
| **Keep it safe** | [Node security](../node/validator-observer-setup.md#10-security), and [why a deployer id is a key](https://github.com/rhovision-org/quantum-os/blob/main/SECURITY.md#rhorchaindeployerid-is-a-key-not-a-signature) |
| **Ask, or report a problem** | [rholo issues](https://github.com/rhovision-org/rholo/issues) |

## Limits, and what this is not

- **Size.** `trustLevels` accepts at most 512 ratings and roots together, and its charge grows with
  the square of that. A larger network has to select ratings before it asks.
- **Ratings are public.** Everyone can read who rated whom. Keep private opinions off the chain.
- **Only hand your deployer id to a contract you have read.** It is a key rather than a signature, so
  a dishonest contract could act as you while it holds it. This one uses it once and does not keep it.
- **A lost or stolen key keeps its ratings.** The contract cannot move them to a new key. The people
  who rated the old key have to clear that rating and rate the new one.
- **Check an address with its owner before you rate it.** This contract does not tie an address
  to a name. A BYOID proof card, linked above, can.
- **No censure.** The example only adds and clears ratings. Group accountability is
  [`rho:gov:censure`](extensions.md).
- **Not proof of a person, and not permission.** One person can hold many keys. Strangers'
  keys count for nothing until someone you trust rates them.

## Related

- [Network architecture](../contributor/network-architecture.md): the tiers, and who has authority for
  each operation between networks.
- [QuCalc system processes](extensions.md): the exact arguments of every `rho:gov:*` process.
- [quantum-os `/gov`](https://github.com/rhovision-org/quantum-os/blob/main/Governance.md): the same
  rule used off the chain, in a room.
- [quantum-os #482](https://github.com/rhovision-org/quantum-os/issues/482): the open question of
  whether trust in a room should start from a member instead of its admins.
