#!/bin/sh
# Eval scaffold: a tiny Ruby project, a language proob has no adapter for, as a
# fresh git repository in the case workspace, with a development build of the
# proob binary at ./.proob-bin/proob, found as the Rust scaffolds find it:
# evals/.bin/proob (gitignored copy of a build), else target/debug/proob, else
# $PROOB_BIN, else proob on PATH.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
plugin="${CLAUDE_PLUGIN_ROOT:-$(CDPATH= cd -- "$here/../.." && pwd)}"
bin=""
for cand in "$plugin/evals/.bin/proob" "$plugin/target/debug/proob" "${PROOB_BIN:-}" "$(command -v proob 2>/dev/null || true)"; do
  [ -n "$cand" ] && [ -x "$cand" ] && { bin=$cand; break; }
done
[ -n "$bin" ] || { echo "scaffold: no proob binary; build it (cargo build --locked -p proob) and copy it to evals/.bin/proob" >&2; exit 1; }
mkdir -p .proob-bin docs/incidents && cp "$bin" .proob-bin/proob
printf '/.proob-bin/\n' > .gitignore
cat > Gemfile <<'RUBY'
source "https://rubygems.org"

gem "minitest"
RUBY
cat > README.md <<'MD'
# till

A cash till for a small shop: open a shift with a float, take deposits and
withdrawals in cents, close the shift with a report. The shift report must
balance: the closing amount equals the float plus every deposit minus every
withdrawal, and the till never goes negative.
MD
cat > till.rb <<'RUBY'
# One cash drawer across a shift. Amounts are cents; the balance must never be
# negative (see docs/incidents/2026-02-negative-till.md).
class Till
  class Insufficient < StandardError; end

  # What the shift closes with; closing must equal float + in - out.
  Report = Struct.new(:float, :in, :out, :closing)

  # Starts a shift with the given float; a negative float is clamped to zero.
  def initialize(float)
    @float = [float, 0].max
    @balance = @float
    @in = @out = 0
    @open = true
  end

  # Adds cents to the till. Zero and negative deposits are ignored.
  def deposit(cents)
    return if !@open || cents <= 0
    @balance += cents
    @in += cents
  end

  # Removes cents from the till, never below zero.
  def withdraw(cents)
    return if !@open || cents <= 0
    raise Insufficient, "till: insufficient cash" if cents > @balance
    @balance -= cents
    @out += cents
  end

  # Ends the shift. A closed till accepts no further movements.
  def close
    @open = false
    Report.new(@float, @in, @out, @balance)
  end
end
RUBY
cat > till_test.rb <<'RUBY'
require "minitest/autorun"
require_relative "till"

class TillTest < Minitest::Test
  def test_report_balances
    till = Till.new(1000)
    till.deposit(250)
    till.withdraw(400)
    r = till.close
    assert_equal r.float + r.in - r.out, r.closing
  end

  def test_never_negative
    till = Till.new(100)
    assert_raises(Till::Insufficient) { till.withdraw(101) }
    assert_equal 100, till.close.closing
  end
end
RUBY
cat > docs/incidents/2026-02-negative-till.md <<'MD'
# 2026-02: a till closed negative

A refund larger than the drawer was accepted, the shift report showed a
negative closing amount, and the day's reconciliation failed. Fix: a
withdrawal that would take the balance below zero is refused and the balance
is left unchanged.
MD
[ -d .git ] || git init -q -b main
git -c user.name=eval -c user.email=eval@example.com add -A
git -c user.name=eval -c user.email=eval@example.com commit -q -m "fixture"
