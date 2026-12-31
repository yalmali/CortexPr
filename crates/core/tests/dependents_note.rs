//! The note at the start of a task: which other files keep or look up
//! the record that the task takes away.

use cortex_core::config::CorePaths;
use cortex_core::store::Store;
use cortex_core::task::TaskStartOptions;

struct Env {
    tmp: tempfile::TempDir,
    store: Store,
    project: String,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("shop");
    let files = [
        (
            "shop/store.py",
            "def get_customer(repo, code):\n    return repo[code]\n\n\ndef load_customers(path):\n    return path\n",
        ),
        (
            "shop/crm/contacts.py",
            "from shop.store import get_customer\n\n\ndef add_contact(repo, account, name):\n    get_customer(repo, account)\n",
        ),
        (
            "shop/crm/loyalty.py",
            "def add_points(repo, customer_code, points):\n    repo[customer_code] = points\n",
        ),
        ("shop/paths.py", "def clean(path):\n    return path\n"),
        (
            "tests/test_store.py",
            "from shop.store import get_customer\n\n\ndef test_get():\n    get_customer({}, 1)\n",
        ),
    ];
    for (path, text) in files {
        let path = ws.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&CorePaths::new(tmp.path().join("home"))).unwrap();
    let project = store.ensure_project_at(&ws).unwrap().id;
    store.index_code(&project).unwrap();
    Env {
        tmp,
        store,
        project,
    }
}

fn start(e: &Env, task: &str) -> String {
    let opts = TaskStartOptions {
        task: task.into(),
        ..Default::default()
    };
    e.store.task_start(&e.project, &opts).unwrap().text
}

const LEFT: &str =
    "`customer` records are also kept or looked up in: shop/crm/{contacts.py,loyalty.py}.";

#[test]
fn nothing_is_said_when_the_setting_is_off() {
    let e = env();
    e.store
        .set_setting_str("code.dependents_note", "false")
        .unwrap();
    assert!(!start(&e, "Add delete_customer(repo, code)").contains("also kept"));
}

#[test]
fn files_that_know_the_record_are_named_when_it_goes() {
    let e = env();
    for task in [
        "Add delete_customer(repo, code) in shop/customers.py",
        "Merge customers that exist twice",
        "Müşteri kodları değişebiliyor, change_customer_code ekle",
    ] {
        let text = start(&e, task);
        assert!(text.contains(LEFT), "{task}: {text}");
    }
}

#[test]
fn other_work_gets_no_note() {
    let e = env();
    for task in [
        "Add a report of customers for each city",
        "Delete the temporary folder after the export",
        "Rename format_phone to phone_text",
    ] {
        let text = start(&e, task);
        assert!(!text.contains("also kept"), "{task}: {text}");
    }
}

#[test]
fn a_word_that_half_the_project_uses_is_no_record() {
    let e = env();
    let shop = e.tmp.path().join("shop/shop");
    for n in 0..25 {
        let text = "def show(customer_code):\n    return customer_code\n";
        std::fs::write(shop.join(format!("page{n}.py")), text).unwrap();
    }
    e.store.index_code(&e.project).unwrap();
    let text = start(&e, "Add delete_customer(repo, code)");
    assert!(!text.contains("also kept"), "{text}");
}
