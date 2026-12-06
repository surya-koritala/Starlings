# Appended to the destructive-storage runner's user data (ci_hosts.py runner_setup `extra`):
# the harness needs the AWS CLI v2 and an SSH client; the runner role supplies credentials.
apt-get install -y -q openssh-client unzip
curl -fsSL https://awscli.amazonaws.com/awscli-exe-linux-x86_64.zip -o /tmp/awscliv2.zip
unzip -q -o /tmp/awscliv2.zip -d /tmp && /tmp/aws/install --update && rm -rf /tmp/aws /tmp/awscliv2.zip
install -d -m 700 -o runner -g runner /home/runner/storage-evidence
