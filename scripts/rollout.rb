#!/usr/bin/env ruby
# frozen_string_literal: true

require "digest"
require "json"
require "open3"
require "tmpdir"

class Rollout
  REPO = "damacus/puepue"
  ROOT = File.expand_path("..", __dir__)
  POLICY = JSON.parse(File.read(File.join(ROOT, ".github/main-ruleset.json")))
  SECRETS = %w[SWAMP_API_KEY SWAMP_SIGNIN_TOKEN RELEASE_PLEASE_TOKEN].freeze
  ARCHIVES = %w[puepue-darwin-aarch64.tar.gz puepue-linux-x86_64.tar.gz].freeze

  def command(*args, input: "")
    out, err, status = Open3.capture3({ "GH_HOST" => "github.com", "GH_PROMPT_DISABLED" => "1" },
                                     *args, stdin_data: input, chdir: ROOT)
    raise "#{args.first} failed. #{err.strip}" unless status.success?

    out.strip
  end

  def api(path, *flags, input: "")
    JSON.parse(command("gh", "api", "repos/#{REPO}/#{path}", *flags, input: input))
  end

  def main
    api("commits/main").fetch("sha")
  end

  def green?(sha)
    checks = api("commits/#{sha}/check-runs?check_name=Puepue%20checks&filter=latest").fetch("check_runs")
    relevant = checks.select { |run| run.dig("app", "id") == 15368 && run["name"] == "Puepue checks" }
    relevant.size == 1 && relevant.first["conclusion"] == "success"
  end

  def protection
    rules = api("rulesets?per_page=100").select { |item| item["name"] == POLICY["name"] }
    return "missing" if rules.empty?
    return "conflict" unless rules.size == 1

    actual = api("rulesets/#{rules.first.fetch('id')}")
    required = POLICY.fetch("rules").first
    matches = actual.fetch("rules").any? do |rule|
      rule["type"] == required["type"] &&
        rule.dig("parameters", "strict_required_status_checks_policy") == true &&
        rule.dig("parameters", "required_status_checks").include?(required["parameters"]["required_status_checks"].first)
    end
    matches && POLICY.except("rules").all? { |k, v| actual[k] == v } ? "active" : "conflict"
  end

  def missing_secrets
    names = command("gh", "secret", "list", "-R", REPO, "--json", "name", "--jq", ".[].name")
    SECRETS - names.lines.map(&:strip)
  end

  def status
    sha = main
    onboarding = api("pulls?state=open&head=damacus:renovate/configure").first
    variables = command("gh", "variable", "list", "-R", REPO, "--json", "name,value",
                        "--jq", '.[] | select(.name=="PUEPUE_RELEASES") | .value')
    { repository: REPO, main: sha, checksPassed: green?(sha), protection: protection,
      missingSecrets: missing_secrets, releasesEnabled: variables.casecmp?("true"),
      renovateOnboarding: onboarding&.fetch("html_url"),
      renovateConfigured: api("git/trees/#{sha}").fetch("tree").any? { |item| item["path"] == "renovate.json" } }
  end

  def configure(action, apply)
    sha = main
    raise "Puepue checks must pass on main" unless green?(sha)

    state = protection
    raise "Existing ruleset differs. Review it manually." if state == "conflict"
    if action == "protect"
      return { protection: state } if state == "active"
      return POLICY unless apply
      raise "Main changed" unless main == sha

      api("rulesets", "--method", "POST", "--input", "-", input: JSON.generate(POLICY))
      raise "Ruleset verification failed" unless protection == "active"

      return { protection: "active" }
    end

    raise "Enable branch protection first" unless state == "active"
    missing = missing_secrets
    raise "Missing repository secrets: #{missing.join(', ')}" unless missing.empty?
    return { readyToEnable: true } unless apply
    raise "Main changed" unless main == sha

    command("gh", "variable", "set", "PUEPUE_RELEASES", "--body", "true", "-R", REPO)
    { releasesEnabled: true }
  end

  def release_sha(tag)
    raise "Expected a release tag such as v0.2.0" unless /\Av\d+\.\d+\.\d+\z/.match?(tag)

    api("commits/refs/tags/#{tag}").fetch("sha")
  end

  def check_tag(tag, build_sha)
    sha = release_sha(tag)
    raise "Release tag #{tag} points to #{sha}, but these archives were built from #{build_sha}" unless sha == build_sha

    { tag: tag, sha: sha }
  end

  def verify(tag)
    sha = release_sha(tag)
    Dir.mktmpdir do |dir|
      command("gh", "release", "download", tag, "-R", REPO, "--dir", dir, "--pattern", "puepue-*")
      ARCHIVES.each do |name|
        path = File.join(dir, name)
        expected = "#{Digest::SHA256.file(path).hexdigest}  #{name}"
        raise "Bad checksum for #{name}" unless File.read("#{path}.sha256").chomp == expected

        command("gh", "attestation", "verify", path, "--repo", REPO,
                "--source-ref", "refs/heads/main", "--source-digest", sha,
                "--signer-workflow", "#{REPO}/.github/workflows/release.yml")
      end
    end
    { tag: tag, sha: sha, verified: ARCHIVES }
  end

  def run(args)
    case args
    when [], ["status"] then status
    when ["protect"], ["protect", "--apply"], ["enable"], ["enable", "--apply"]
      configure(args.first, args.last == "--apply")
    else
      return check_tag(args[1], args[2]) if args.length == 3 && args.first == "check-tag"
      return verify(args.last) if args.length == 2 && args.first == "verify"

      raise "Usage: rollout.rb [status | protect [--apply] | enable [--apply] | check-tag TAG SHA | verify TAG]"
    end
  end
end

if $PROGRAM_NAME == __FILE__
  begin
    puts JSON.pretty_generate(Rollout.new.run(ARGV))
  rescue StandardError => e
    abort e.message
  end
end
