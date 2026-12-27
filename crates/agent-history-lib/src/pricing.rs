//! User-overridable per-token pricing for local session cost estimates.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

use crate::harness::Harness;
use crate::transcript::{TokenUsage, Transcript, UsageRecord};

const DEFAULT_PRICING: &str = include_str!("pricing.json");
const TOKENS_PER_MILLION: f64 = 1_000_000.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PricingTable {
    pub models: BTreeMap<String, ModelPricing>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    #[serde(default)]
    pub aliases: Vec<String>,
    pub input_per_million: f64,
    pub cached_input_per_million: f64,
    pub cache_write_per_million: f64,
    pub output_per_million: f64,
    #[serde(default)]
    pub long_context: Option<LongContextPricing>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LongContextPricing {
    pub threshold_input_tokens: u64,
    pub input_per_million: f64,
    pub cached_input_per_million: f64,
    pub cache_write_per_million: f64,
    pub output_per_million: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CostEstimate {
    pub amount: f64,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CurrencyConversion {
    pub from: String,
    pub to: String,
    pub rate: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PricingBook {
    by_harness: HashMap<Harness, PricingTable>,
    currency_conversion: CurrencyConversion,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PricingFile {
    currency_conversion: Option<CurrencyConversion>,
    models: BTreeMap<String, ModelPricing>,
}

impl PricingTable {
    fn apply(&mut self, overrides: BTreeMap<String, ModelPricing>) {
        for (name, pricing) in overrides {
            let target = self
                .models
                .iter()
                .find(|(default_name, default_pricing)| {
                    same_model_name(default_name, &name)
                        || default_pricing
                            .aliases
                            .iter()
                            .any(|alias| same_model_name(alias, &name))
                })
                .map(|(default_name, _)| default_name.clone())
                .unwrap_or_else(|| name.clone());
            let mut pricing = pricing;
            if let Some(default) = self.models.get(&target) {
                if pricing.aliases.is_empty() {
                    pricing.aliases.clone_from(&default.aliases);
                }
                if pricing.long_context.is_none() {
                    pricing.long_context.clone_from(&default.long_context);
                }
            }
            self.models.insert(target, pricing);
        }
    }

    pub fn model(&self, name: &str) -> Option<&ModelPricing> {
        self.models
            .iter()
            .find(|(model, pricing)| {
                same_model_name(model, name)
                    || pricing
                        .aliases
                        .iter()
                        .any(|alias| same_model_name(alias, name))
            })
            .map(|(_, pricing)| pricing)
    }

    /// Returns `None` unless every usage record has a known model and price.
    /// This avoids presenting a partial subtotal as the Session's total.
    fn estimate_usd(&self, transcript: &Transcript) -> Option<f64> {
        self.estimate_records_usd(&transcript.usage_records)
    }

    fn estimate_records_usd(&self, records: &[UsageRecord]) -> Option<f64> {
        if records.is_empty() {
            return None;
        }
        let mut amount = 0.0;
        for record in records {
            let model = record.model.as_deref()?;
            let pricing = self.model(model)?;
            let input_rate = pricing.rates_for(record.context_tokens)?;
            amount += token_cost(record.usage, input_rate);
        }
        Some(amount)
    }
}

impl Default for PricingBook {
    fn default() -> Self {
        let defaults = default_pricing_file();
        let generic = PricingTable {
            models: defaults.models,
        };
        Self {
            by_harness: Harness::all()
                .iter()
                .copied()
                .map(|harness| (harness, generic.clone()))
                .collect(),
            currency_conversion: defaults
                .currency_conversion
                .expect("bundled pricing JSON includes currency conversion"),
        }
    }
}

impl PricingBook {
    /// Loads the pricing layers in order: bundled generic, bundled
    /// harness-specific, user generic, then user harness-specific.
    pub fn load(app_dir: Option<&Path>, user_dir: &Path) -> Result<Self, String> {
        let defaults = default_pricing_file();
        let mut currency_conversion = defaults
            .currency_conversion
            .expect("bundled pricing JSON includes currency conversion");
        let mut generic = PricingTable {
            models: defaults.models,
        };
        if let Some(app_dir) = app_dir {
            let app_generic = read_pricing_file(&app_dir.join("pricing.json"))?;
            generic.apply(app_generic.models);
            if let Some(conversion) = app_generic.currency_conversion {
                currency_conversion = conversion;
            }
        }
        let user_generic = read_pricing_file(&user_dir.join("pricing.json"))?;
        if let Some(conversion) = &user_generic.currency_conversion {
            currency_conversion = conversion.clone();
        }
        let mut by_harness = HashMap::new();
        for harness in Harness::all().iter().copied() {
            let mut table = generic.clone();
            if let Some(app_dir) = app_dir {
                table.apply(read_harness_models(
                    &app_dir.join(harness_pricing_file(harness)),
                )?);
            }
            table.apply(user_generic.models.clone());
            table.apply(read_harness_models(
                &user_dir.join(harness_pricing_file(harness)),
            )?);
            by_harness.insert(harness, table);
        }
        Ok(Self {
            by_harness,
            currency_conversion,
        })
    }

    pub fn estimate(&self, harness: Harness, transcript: &Transcript) -> Option<CostEstimate> {
        let amount = self.by_harness.get(&harness)?.estimate_usd(transcript)?;
        Some(CostEstimate {
            amount: amount * self.currency_conversion.rate,
            currency: self.currency_conversion.to.clone(),
        })
    }

    pub fn estimate_records(
        &self,
        harness: Harness,
        records: &[UsageRecord],
    ) -> Option<CostEstimate> {
        let amount = self
            .by_harness
            .get(&harness)?
            .estimate_records_usd(records)?;
        Some(CostEstimate {
            amount: amount * self.currency_conversion.rate,
            currency: self.currency_conversion.to.clone(),
        })
    }

    pub fn models_are_priced(&self, harness: Harness, records: &[UsageRecord]) -> bool {
        let Some(table) = self.by_harness.get(&harness) else {
            return false;
        };
        !records.is_empty()
            && records.iter().all(|record| {
                record
                    .model
                    .as_deref()
                    .is_some_and(|model| table.model(model).is_some())
            })
    }
}

impl ModelPricing {
    fn rates_for(&self, context_tokens: Option<u64>) -> Option<Rates> {
        if let Some(long) = &self.long_context {
            let tokens = context_tokens?;
            if tokens > long.threshold_input_tokens {
                return Some(Rates {
                    input: long.input_per_million,
                    cached_input: long.cached_input_per_million,
                    cache_write: long.cache_write_per_million,
                    output: long.output_per_million,
                });
            }
        }
        Some(Rates {
            input: self.input_per_million,
            cached_input: self.cached_input_per_million,
            cache_write: self.cache_write_per_million,
            output: self.output_per_million,
        })
    }
}

impl CostEstimate {
    pub fn display(&self) -> String {
        let amount = if self.amount > 0.0 && self.amount < 0.01 {
            format!("{:.4}", self.amount)
        } else {
            format!("{:.2}", self.amount)
        };
        let symbol = match self.currency.as_str() {
            "USD" => "$".to_string(),
            "EUR" => "€".to_string(),
            "GBP" => "£".to_string(),
            "JPY" => "¥".to_string(),
            currency => format!("{currency} "),
        };
        format!("≈ {symbol}{amount}")
    }
}

#[derive(Clone, Copy)]
struct Rates {
    input: f64,
    cached_input: f64,
    cache_write: f64,
    output: f64,
}

fn token_cost(usage: TokenUsage, rates: Rates) -> f64 {
    (usage.input as f64 * rates.input
        + usage.cached as f64 * rates.cached_input
        + usage.cache_write as f64 * rates.cache_write
        + usage.output as f64 * rates.output)
        / TOKENS_PER_MILLION
}

fn same_model_name(left: &str, right: &str) -> bool {
    normalize_model_name(left) == normalize_model_name(right)
}

fn read_pricing_file(path: &Path) -> Result<PricingFile, String> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PricingFile::default());
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let file: PricingFile =
        serde_json::from_str(&contents).map_err(|error| format!("{}: {error}", path.display()))?;
    if let Some(conversion) = &file.currency_conversion {
        validate_conversion(conversion).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(file)
}

fn read_harness_models(path: &Path) -> Result<BTreeMap<String, ModelPricing>, String> {
    let file = read_pricing_file(path)?;
    if file.currency_conversion.is_some() {
        return Err(format!(
            "{}: currency_conversion belongs in generic pricing.json",
            path.display()
        ));
    }
    Ok(file.models)
}

fn default_pricing_file() -> PricingFile {
    serde_json::from_str(DEFAULT_PRICING).expect("bundled pricing JSON is valid")
}

fn validate_conversion(conversion: &CurrencyConversion) -> Result<(), String> {
    if conversion.from != "USD" {
        return Err("currency_conversion.from must be USD because model rates are in USD".into());
    }
    if conversion.to.is_empty() {
        return Err("currency_conversion.to must not be empty".into());
    }
    if !conversion.rate.is_finite() || conversion.rate <= 0.0 {
        return Err("currency_conversion.rate must be a positive finite number".into());
    }
    Ok(())
}

fn harness_pricing_file(harness: Harness) -> String {
    let name = match harness {
        Harness::Claude => "claude",
        Harness::Codex => "codex",
        Harness::Droid => "droid",
        Harness::Opencode => "opencode",
        Harness::Antigravity => "antigravity",
    };
    format!("pricing.{name}.json")
}

fn normalize_model_name(name: &str) -> String {
    let unqualified = name.rsplit(['/', ':']).next().unwrap_or(name);
    let unqualified = unqualified
        .rsplit_once('-')
        .filter(|(_, suffix)| suffix.len() == 8 && suffix.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(unqualified, |(model, _)| model);
    unqualified
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect()
}
