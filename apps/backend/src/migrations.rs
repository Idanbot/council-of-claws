use sqlx::{
    migrate::{Migrate, MigrateError},
    PgPool,
};

pub async fn run(pool: &PgPool) -> Result<(), MigrateError> {
    let mut migrator = sqlx::migrate!("./migrations");
    // The original seed migration also deleted live data. Accept its exact checksum
    // only where it already ran. Never execute its DELETEs or change SQLx history.
    const SEED: i64 = 20240418000004;
    const ORIGINAL: &str = "020248526a3b678a1006fd9e057cd6fb3ac05cf02c412ca18b22ee692fc02e00c700b0b8c0bd3a2ddc4c7553444b126b";
    let mut conn = pool.acquire().await?;
    conn.ensure_migrations_table().await?;
    for applied in conn.list_applied_migrations().await? {
        if applied.version == SEED && hex::encode(&applied.checksum) == ORIGINAL {
            let seed = migrator
                .migrations
                .to_mut()
                .iter_mut()
                .find(|m| m.version == SEED)
                .expect("seed migration");
            seed.checksum = applied.checksum;
        }
    }
    migrator.run_direct(&mut *conn).await
}
