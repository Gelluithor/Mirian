//! Command-line tools run on the server, such as `mirian reset-password`.

use std::path::Path;

use anyhow::{Context, bail};

use crate::auth::password;
use crate::{DB_FILE, audit, db};

/// Resets a password without e-mail: must run as root (or as the owner of the database).
///
/// Every session of the user is ended, so other devices must sign in again.
///
/// # Errors
/// Fails when not permitted, the user is unknown or the password is rejected.
#[allow(clippy::print_stdout, reason = "interactive command-line output")]
pub async fn reset_password(
    data_dir: &Path,
    username: Option<&str>,
    generate: bool,
    disable_totp: bool,
) -> anyhow::Result<()> {
    let db_path = data_dir.join(DB_FILE);
    if !db_path.exists() {
        bail!(
            "no database at {} (is --data-dir correct? the panel creates it on first start)",
            db_path.display()
        );
    }
    check_permission(&db_path)?;

    let pool = db::open(&db_path).await?;
    let users: Vec<(i64, String)> = sqlx::query_as("SELECT id, username FROM users ORDER BY id")
        .fetch_all(&pool)
        .await?;
    let (user_id, name) = match (username, users.as_slice()) {
        (_, []) => bail!("no account exists yet; open the panel and finish the first-run setup"),
        (Some(wanted), _) => users
            .iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(wanted))
            .cloned()
            .with_context(|| format!("no account named {wanted:?}"))?,
        (None, [only]) => only.clone(),
        (None, _) => {
            let names: Vec<&str> = users.iter().map(|(_, n)| n.as_str()).collect();
            bail!(
                "several accounts exist ({}); choose one with --username",
                names.join(", ")
            );
        }
    };

    let new_password = if generate {
        password::passphrase()?
    } else {
        let first = rpassword::prompt_password(format!("New password for {name}: "))
            .context("cannot read password")?;
        let strength = password::assess(&first, &name);
        if !strength.acceptable {
            bail!(
                "password rejected ({}): use at least {} characters, ideally several words, \
                 or run with --generate",
                strength.problem.unwrap_or("too_weak"),
                password::MIN_CHARS
            );
        }
        let second =
            rpassword::prompt_password("Repeat the password: ").context("cannot read password")?;
        if first != second {
            bail!("the passwords do not match");
        }
        first
    };

    let hash = password::hash(new_password.clone()).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE users SET password_hash = ?, password_changed_at = ? WHERE id = ?")
        .bind(&hash)
        .bind(db::now())
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let ended = sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    if disable_totp {
        crate::auth::totp::turn_off(&pool, user_id).await?;
        audit::record(
            &pool,
            Some(&name),
            "totp.disabled",
            Some("turned off on the server"),
            None,
        )
        .await;
    }
    audit::record(
        &pool,
        Some(&name),
        "password.reset_cli",
        Some(&format!(
            "password reset on the server; {ended} sessions ended"
        )),
        None,
    )
    .await;
    pool.close().await;
    restore_ownership(&db_path);

    println!("Password for {name} was reset. {ended} session(s) were signed out.");
    if disable_totp {
        println!("Two-factor authentication is off; turn it on again in Settings.");
    }
    if generate {
        println!("New password: {new_password}");
        println!("Store it in a password manager; it is not shown again.");
    }
    Ok(())
}

#[cfg(unix)]
fn check_permission(db_path: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let euid = rustix::process::geteuid().as_raw();
    let owner = std::fs::metadata(db_path)
        .with_context(|| format!("cannot read {}", db_path.display()))?
        .uid();
    if euid == 0 || euid == owner {
        Ok(())
    } else {
        bail!("permission denied: run as root, e.g. `sudo mirian reset-password`")
    }
}

#[cfg(not(unix))]
fn check_permission(_db_path: &Path) -> anyhow::Result<()> {
    Ok(())
}

/// When run as root, SQLite may create `-wal`/`-shm` files owned by root, which the
/// service user could then not open. Give them back to the database owner.
#[cfg(unix)]
fn restore_ownership(db_path: &Path) {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(db_path) else {
        return;
    };
    for suffix in ["-wal", "-shm"] {
        let mut name = db_path.as_os_str().to_owned();
        name.push(suffix);
        let path = std::path::PathBuf::from(name);
        if path.exists()
            && let Err(err) = std::os::unix::fs::chown(&path, Some(meta.uid()), Some(meta.gid()))
        {
            tracing::warn!(error = %err, file = %path.display(), "cannot restore file owner");
        }
    }
}

#[cfg(not(unix))]
fn restore_ownership(_db_path: &Path) {}
