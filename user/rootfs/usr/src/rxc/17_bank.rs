struct Account {
    id: u32,
    owner: String,
    balance: i32,
}

struct Bank {
    accounts: Vec<Account>,
    next_id: u32,
}

impl Bank {
    fn new() -> Bank {
        Bank { accounts: Vec::new(), next_id: 1 }
    }
    fn open(&mut self, owner: &str, deposit: i32) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.accounts.push(Account { id, owner: String::from(owner), balance: deposit });
        id
    }
    fn find(&mut self, id: u32) -> Option<usize> {
        for i in 0..self.accounts.len() {
            if self.accounts[i].id == id {
                return Some(i);
            }
        }
        None
    }
    fn transfer(&mut self, from: u32, to: u32, amount: i32) -> Result<(), String> {
        let fi = match self.find(from) {
            Some(i) => i,
            None => return Err(format!("no account {}", from)),
        };
        let ti = match self.find(to) {
            Some(i) => i,
            None => return Err(format!("no account {}", to)),
        };
        if self.accounts[fi].balance < amount {
            return Err(String::from("insufficient funds"));
        }
        self.accounts[fi].balance -= amount;
        self.accounts[ti].balance += amount;
        Ok(())
    }
    fn report(&self) {
        for i in 0..self.accounts.len() {
            let a = &self.accounts[i];
            println!("#{} {}: {}", a.id, a.owner, a.balance);
        }
    }
}

fn main() {
    let mut bank = Bank::new();
    let alice = bank.open("alice", 100);
    let bob = bank.open("bob", 20);
    match bank.transfer(alice, bob, 30) {
        Ok(()) => println!("transfer ok"),
        Err(e) => println!("error: {}", e),
    }
    match bank.transfer(bob, alice, 500) {
        Ok(()) => println!("transfer ok"),
        Err(e) => println!("error: {}", e),
    }
    match bank.transfer(alice, 99, 1) {
        Ok(()) => println!("transfer ok"),
        Err(e) => println!("error: {}", e),
    }
    bank.report();
}
