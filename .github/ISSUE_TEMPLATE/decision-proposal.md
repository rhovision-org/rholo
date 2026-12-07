---
name: Decision proposal
about: Propose a change that adds a type, kind, wire form, state field, accessor, or second formalization
title: "[decision] "
labels: ""
assignees: ""
---

<!--
Use this when the change is an architecture decision, not a defect fix: a new type, asset kind,
state field, wire form, accessor family, or a second formalization of an existing law.

A normal defect fix does not need this template. A finding does not spawn an issue by itself: an
issue is opened when someone commits to the work and names the owner and the next action.

The policy is docs/src/contributor/contribution-policy.md; the binding rules are in AGENTS.md. The
default is no new type, no second home and no new surface; this proposal has to make the case. The
oracle is the law register (AGENTS.md; spec/LAWS.md), not the Scala code and not another
implementation's model.
-->

## Consumer and use

<!-- Who needs this, and for what concrete task? A named consumer, not "developers". -->

## Gain over what exists

<!-- What is missing after the current surface? A before/after or a failed use case. -->

## Surface and semantics

<!-- Which existing kind, op, reply or document changes? New behaviours, refusal strings, shapes. -->

## Type impact

<!-- Does it add a type, kind, wire form, state field or accessor? If yes, why can no existing
shape carry the gain? If this is an Agoric exception, say so explicitly. -->

## Bounded domain and non-claims

<!-- What is explicitly in, and what is explicitly out? FFI surfaces are bounded by construction. -->

## Law / register impact

<!-- Name the row. In-place amendment, or a second home? Why? Changing how a law is stated is a
change to the oracle, and it is decided before it is implemented. -->

## Evidence plan

<!-- Which tests, which gates, what a green result looks like. -->

## Owner and next action

<!-- Who is doing the work, and what happens next. An issue with no owner closes. -->
