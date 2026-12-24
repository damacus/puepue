# frozen_string_literal: true

require "minitest/autorun"
require_relative "rollout"

class FakeHub < Rollout
  attr_accessor :checks, :ruleset, :secrets, :corrupt, :heads
  attr_reader :writes, :verified

  def initialize
    @checks = [{ "app" => { "id" => 15368 }, "name" => "Puepue checks", "conclusion" => "success" }]
    @secrets = SECRETS
    @writes = []
    @verified = []
    @heads = []
  end

  def api(path, *flags, input: "")
    case path
    when "commits/main", "commits/refs/tags/v0.2.0" then { "sha" => heads.shift || "a" * 40 }
    when /check-runs/ then { "check_runs" => checks }
    when "rulesets?per_page=100" then ruleset ? [ruleset.merge("id" => 7)] : []
    when "rulesets/7" then ruleset
    when "rulesets"
      raise unless flags.include?("POST")
      writes << :protect
      self.ruleset = JSON.parse(input)
    when /pulls/ then [{ "html_url" => "onboarding" }]
    when /git\/trees/ then { "tree" => [] }
    else raise "Unexpected API call #{path}"
    end
  end

  def command(*args, input: "")
    case args.take(3)
    when %w[gh secret list] then secrets.join("\n")
    when %w[gh variable list] then ""
    when %w[gh variable set] then writes << :enable
    when %w[gh release download]
      ARCHIVES.each do |name|
        path = File.join(args[args.index("--dir") + 1], name)
        File.write(path, "package")
        File.write("#{path}.sha256", "#{Digest::SHA256.file(path).hexdigest}  #{name}\n")
        File.write(path, "changed") if corrupt
      end
    when %w[gh attestation verify] then verified << args
    else raise "Unexpected command #{args}"
    end
  end
end

class RolloutTest < Minitest::Test
  def setup
    @hub = FakeHub.new
  end

  def test_status_and_previews_are_read_only
    assert_equal "onboarding", @hub.run([])[:renovateOnboarding]
    assert_equal Rollout::POLICY, @hub.run(["protect"])
    @hub.ruleset = Rollout::POLICY
    assert @hub.run(["enable"])[:readyToEnable]
    assert_empty @hub.writes
  end

  def test_rejects_failed_spoofed_or_missing_checks
    check = @hub.checks.first
    [[], [check.merge("conclusion" => "failure")], [check.merge("app" => { "id" => 1 })]].each do |checks|
      @hub.checks = checks
      assert_raises(RuntimeError) { @hub.run(%w[protect --apply]) }
    end
    assert_empty @hub.writes
  end

  def test_rejects_changed_main_and_conflicting_rules
    @hub.heads = %w[before after]
    assert_raises(RuntimeError) { @hub.run(%w[protect --apply]) }
    @hub.ruleset = Rollout::POLICY.merge("enforcement" => "disabled")
    assert_raises(RuntimeError) { @hub.run(%w[protect --apply]) }
    assert_empty @hub.writes
  end

  def test_enable_requires_protection_and_secrets
    assert_raises(RuntimeError) { @hub.run(%w[enable --apply]) }
    2.times { @hub.run(%w[protect --apply]) }
    @hub.secrets = []
    assert_raises(RuntimeError) { @hub.run(%w[enable --apply]) }
    @hub.secrets = Rollout::SECRETS
    @hub.run(%w[enable --apply])
    assert_equal %i[protect enable], @hub.writes
  end

  def test_release_requires_the_build_commit_before_upload
    sha = "a" * 40
    assert_equal sha, @hub.run(["check-tag", "v0.2.0", sha])[:sha]
    error = assert_raises(RuntimeError) { @hub.run(["check-tag", "v0.2.0", "b" * 40]) }
    assert_match(/archives were built from/, error.message)
    assert_raises(RuntimeError) { @hub.run(["check-tag", "main", sha]) }
  end

  def test_verifies_both_archives_for_tagged_commit
    @hub.run(%w[verify v0.2.0])
    assert_equal 2, @hub.verified.length
    @hub.verified.each do |args|
      assert_includes args, "a" * 40
      assert_includes args, "damacus/puepue/.github/workflows/release.yml"
    end
  end

  def test_rejects_corrupt_archives_and_unexpected_arguments
    @hub.corrupt = true
    assert_raises(RuntimeError) { @hub.run(%w[verify v0.2.0]) }
    assert_raises(RuntimeError) { @hub.run(%w[verify --latest]) }
    assert_raises(RuntimeError) { @hub.run(%w[protect --apply extra]) }
    assert_empty @hub.verified
    assert_empty @hub.writes
  end
end
