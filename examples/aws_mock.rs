//! Runs the mock AWS endpoints (SSO OIDC, SSO portal, Bedrock runtime) for trying Gizmo's
//! Bedrock sign-in by hand on a machine with no AWS access:
//!
//!   cargo run --example aws_mock [port]        (default port 4599)
//!
//! Then start a *test* Gizmo in another terminal with the variables this prints. They belong in
//! that one terminal only: never set them for your user or machine.

#[path = "../tests/support/aws_mock.rs"]
mod aws_mock;

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let port = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(4599);
    let mock = aws_mock::AwsMock::start(port).await?;
    let url = mock.url();
    println!("Mock AWS (SSO OIDC, SSO portal, Bedrock runtime) on {url}");
    println!();
    println!("In the terminal that starts the test Gizmo (PowerShell), with a scratch folder:");
    println!("  $scratch = Join-Path $env:TEMP 'gizmo-aws-mock'");
    println!("  New-Item -ItemType Directory -Force $scratch | Out-Null");
    println!("  $env:HOME = $scratch; $env:USERPROFILE = $scratch; $env:GIZMO_HOME = \"$scratch\\gizmo\"");
    println!("  $env:AWS_ENDPOINT_URL_SSO_OIDC = '{url}'");
    println!("  $env:AWS_ENDPOINT_URL_SSO = '{url}'");
    println!("  $env:AWS_ENDPOINT_URL_BEDROCK_RUNTIME = '{url}'");
    println!();
    println!("In Settings: SSO start URL {}", mock.start_url());
    println!(
        "Sign-in is approved on the second poll; user code {}.",
        aws_mock::USER_CODE
    );
    println!("Converse always answers: {}", aws_mock::REPLY);
    println!("To see an expired sign-in: open {url}/mock/refresh-fails/true and");
    println!("{url}/mock/advance/7200, then set expiresAt in the scratch folder's");
    println!(r".aws\sso\cache\*.json to a past time.");
    println!("Ctrl+C stops it.");
    tokio::signal::ctrl_c().await
}
